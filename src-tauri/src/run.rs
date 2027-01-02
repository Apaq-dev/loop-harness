//! Pipeline run orchestration + the loop engine.
//!
//! `run_pipeline` executes a pipeline's top-level steps in order. Leaf steps
//! (`command`/`gate`/`agent`) are run by `exec_step`; `loop` steps are run by
//! `exec_loop`, which repeats its children until the gate passes or a
//! termination condition trips, resuming agent sessions and feeding the gate's
//! output back as the next prompt. DB locks are held only in short synchronous
//! scopes — never across an `.await`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{oneshot, Semaphore};
use uuid::Uuid;

use crate::agent::{self, AgentRun};
use crate::db::Db;
use crate::executor;
use crate::git;
use crate::knowledge;
use crate::power;

/// Per-session cancellation flags, managed as Tauri state so `stop_session` can
/// signal a run started by `run_pipeline`.
#[derive(Default)]
pub struct Cancels(pub Mutex<HashMap<String, Arc<AtomicBool>>>);

/// A paused run waiting at a `wait` checkpoint: the runner awaits `notify`;
/// `continue_session` stores optional steering text and wakes it.
pub struct WaitSignal {
    pub notify: tokio::sync::Notify,
    pub guidance: Mutex<Option<String>>,
    /// `Some(false)` = the dev requested changes (revise); the wait "fails" so a
    /// loop phase re-runs its agent with the feedback. Defaults to approve.
    pub approved: Mutex<Option<bool>>,
}

/// Per-session wait signals (session_id -> signal while paused at a checkpoint).
#[derive(Default)]
pub struct Waits(pub Mutex<HashMap<String, Arc<WaitSignal>>>);

/// Per-session live steering text (session_id -> the shared `{{guidance}}` cell),
/// so `steer_session` can nudge a running loop between steps. (#3)
#[derive(Default)]
pub struct Steers(pub Mutex<HashMap<String, Arc<Mutex<String>>>>);

/// Per-session ownership lock for the agent's `claude` thread. Both the loop
/// driver (when it resumes after a checkpoint) and the checkpoint chat (for the
/// duration of a turn) acquire it, so the same claude session is never resumed by
/// two writers at once — correctness no longer rests on a membership check. (arch-H1)
#[derive(Default)]
pub struct AgentLocks(pub Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

/// Get (or create) the agent lock for a session.
pub fn agent_lock(app: &AppHandle, session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let reg = app.state::<AgentLocks>();
    let mut map = reg.0.lock().unwrap();
    map.entry(session_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Set steering text for a running session; the next agent step folds it into
/// its prompt as `{{guidance}}`. Unlike a `wait`, this doesn't pause anything.
#[tauri::command]
pub fn steer_session(app: AppHandle, session_id: String, text: String) -> Result<(), String> {
    let reg = app.state::<Steers>();
    let map = reg.0.lock().map_err(|e| e.to_string())?;
    if let Some(cell) = map.get(&session_id) {
        *cell.lock().map_err(|e| e.to_string())? = text;
    }
    Ok(())
}

/// Resume a session paused at a `wait` checkpoint, optionally with steering text
/// that later agent steps can reference as `{{guidance}}`.
#[tauri::command]
pub fn continue_session(
    app: AppHandle,
    session_id: String,
    guidance: Option<String>,
    approved: Option<bool>,
) -> Result<(), String> {
    // (H1) A checkpoint chat turn resumes the same claude session the loop will
    // `--resume` next. If one is still streaming, resuming the loop now would run
    // two writers against that session → transcript corruption. Refuse until the
    // in-flight turn finishes (its ChatCancels entry is cleared on completion).
    let turn_in_flight = app
        .state::<crate::chat::ChatCancels>()
        .0
        .lock()
        .map(|m| m.contains_key(&session_id))
        .unwrap_or(false);
    if turn_in_flight {
        return Err("The agent is still replying — wait for it to finish, then continue.".into());
    }
    let reg = app.state::<Waits>();
    let map = reg.0.lock().map_err(|e| e.to_string())?;
    if let Some(sig) = map.get(&session_id) {
        *sig.guidance.lock().map_err(|e| e.to_string())? = guidance;
        *sig.approved.lock().map_err(|e| e.to_string())? = approved;
        sig.notify.notify_one();
    }
    Ok(())
}

/// Options for a run. Defaults = foreground single run with no isolation.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct RunOpts {
    /// Run in an isolated git worktree + branch (requires the working dir to be a repo).
    pub worktree: bool,
    /// Substituted into agent prompts as `{{key}}` (e.g. `task` for multi-issue batches).
    pub vars: BTreeMap<String, String>,
}

/// Replace `{{key}}` placeholders in a prompt with the run's variables.
fn substitute(template: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

/// Read `KEY=VALUE` lines from `.loop/vars.env` in the worktree, if present, so
/// an earlier step can hand values to later steps' `{{placeholders}}` (e.g. an
/// MR iid for a `gitlab_mr` gate). Blank lines and `#` comments are ignored.
fn read_vars_env(cwd: &Path) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Ok(text) = std::fs::read_to_string(cwd.join(".loop").join("vars.env")) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    m.insert(k.to_string(), v.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    m
}

/// Substitution vars for this moment: `.loop/vars.env` overlaid by the launch
/// vars (launch wins on conflict). Read fresh per step so values a step writes
/// are visible to later steps.
fn effective_vars(cwd: &Path, launch: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut m = read_vars_env(cwd);
    for (k, v) in launch {
        m.insert(k.clone(), v.clone());
    }
    m
}

/// Request cancellation of a session and report what will happen. A running step
/// stops after it finishes; a session paused at a `wait` is woken and ends
/// `cancelled`; a session with no live run in this process (e.g. left over from a
/// previous launch) is marked `cancelled` directly. (#32)
#[tauri::command]
pub fn stop_session(app: AppHandle, session_id: String) -> Result<String, String> {
    let cancels = app.state::<Cancels>();
    let had_flag = {
        let map = cancels.0.lock().map_err(|e| e.to_string())?;
        match map.get(&session_id) {
            Some(flag) => {
                flag.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    };
    // Wake a checkpoint so the wait observes the cancel and ends.
    let waits = app.state::<Waits>();
    let at_checkpoint = {
        let w = waits.0.lock().map_err(|e| e.to_string())?;
        match w.get(&session_id) {
            Some(sig) => {
                sig.notify.notify_one();
                true
            }
            None => false,
        }
    };
    if had_flag {
        Ok(if at_checkpoint {
            "Stopping the checkpoint…".into()
        } else {
            "Will stop after the current step.".into()
        })
    } else {
        // No live run here — finish it (sets ended_at + rolls up spend) so it can
        // be deleted and doesn't look perpetually open. (L1)
        with_conn(&app, |c| session::finish_session(c, &session_id, "cancelled"))?;
        emit_status(&app, &session_id, "cancelled");
        Ok("Not running in this app session — marked cancelled.".into())
    }
}
use crate::model::{
    CommandStep, GateSource, LoopStep, ParallelStep, PipelineDefinition, Step, StepKind, Termination,
};
use crate::{pipeline, session};

#[derive(Clone, Serialize)]
struct StepEvent {
    session_id: String,
    step_run_id: String,
    step_index: usize,
    iteration: i64,
    name: String,
    kind: &'static str,
    status: String,
    exit_code: Option<i32>,
}

#[derive(Clone, Serialize)]
struct StatusEvent {
    session_id: String,
    status: String,
}

struct Ctx<'a> {
    app: &'a AppHandle,
    session_id: &'a str,
    sessions_dir: &'a Path,
    default_cwd: &'a Path,
    def: &'a PipelineDefinition,
    cancel: &'a AtomicBool,
    vars: &'a BTreeMap<String, String>,
    /// Knowledge-base key for this run (the session's repo, else working dir).
    project: &'a str,
    /// The registered repo this session runs against, so experts resolve per repo.
    repo_id: Option<&'a str>,
    /// Latest steering text from a `wait` checkpoint; substituted as `{{guidance}}`.
    guidance: &'a Mutex<String>,
}

struct StepOutcome {
    status: String,
    /// Combined output (command/gate) used as loop feedback; empty for agents.
    captured: String,
    cost_usd: f64,
    tokens: u64,
}

/// Checkpoint of an in-progress loop, persisted each iteration so a resumed run
/// continues mid-loop with its agent threads and budget intact.
#[derive(Serialize, Deserialize, Default, Clone)]
struct LoopResume {
    /// Iterations already completed.
    iteration: u32,
    /// child step id -> the `claude` session id to `--resume`.
    agent_sessions: BTreeMap<String, String>,
    /// child step ids that have run at least once (→ use the feedback prompt).
    used: Vec<String>,
    cost_usd: f64,
    tokens: u64,
    last_gate_output: String,
    /// Wall-clock seconds already spent in this loop, so `time_budget` survives a
    /// resume instead of restarting the clock. (M4)
    #[serde(default)]
    elapsed_secs: u64,
}

/// Which top-level step the checkpoint belongs to, plus its loop state.
#[derive(Serialize, Deserialize, Clone)]
struct RunResume {
    step_index: usize,
    loop_state: LoopResume,
}

fn pass_fail(passed: bool) -> String {
    if passed { "passed" } else { "failed" }.to_string()
}

fn kind_name(kind: &StepKind) -> &'static str {
    match kind {
        StepKind::Command(_) => "command",
        StepKind::Agent(_) => "agent",
        StepKind::Gate(_) => "gate",
        StepKind::Loop(_) => "loop",
        StepKind::Parallel(_) => "parallel",
        StepKind::Wait(_) => "wait",
    }
}

/// Lock the DB for one short synchronous operation. Never call across `.await`.
fn with_conn<R>(
    app: &AppHandle,
    f: impl FnOnce(&Connection) -> Result<R, String>,
) -> Result<R, String> {
    let st = app.state::<Db>();
    let conn = st.inner().0.lock().map_err(|e| e.to_string())?;
    f(&conn)
}

/// Build the prompt for an agent retry inside a loop from the gate's output.
fn feedback_prompt(template: Option<&str>, gate_output: &str) -> String {
    match template {
        Some(tpl) if !tpl.trim().is_empty() => tpl.replace("{{gate_output}}", gate_output),
        _ => format!(
            "The checks did not pass. Output:\n\n{gate_output}\n\nPlease fix the issues so the checks pass."
        ),
    }
}

/// Capture the session's cumulative diff (vs. `.loop/base.txt`) and store it as
/// the single `diff` artifact. Called at each `wait` (so you can review the
/// changes at a checkpoint) and at run end. Best-effort. (#1)
fn capture_session_diff(app: &AppHandle, session_id: &str, cwd: &Path, sessions_dir: &Path) {
    if !git::is_repo(cwd) {
        return;
    }
    let base = std::fs::read_to_string(cwd.join(".loop").join("base.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut diff = git::capture(cwd, base.as_deref());
    const MAX_DIFF: usize = 1_000_000;
    if diff.len() > MAX_DIFF {
        diff.truncate(MAX_DIFF);
        diff.push_str("\n\n… diff truncated (too large to display) …\n");
    }
    if diff.trim().is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(sessions_dir);
    let diff_path = sessions_dir.join("session.diff");
    if std::fs::write(&diff_path, &diff).is_ok() {
        let meta = serde_json::json!({ "base": base }).to_string();
        let path_str = diff_path.to_string_lossy().into_owned();
        let _ = with_conn(app, |c| {
            session::upsert_artifact(c, session_id, None, "diff", &path_str, Some(&meta))
        });
    }
}

/// Recompute the session's diff artifact on demand, for changes made outside the
/// normal step flow — e.g. the checkpoint chat, where the agent edits files in
/// place while the run is paused. Best-effort. (#1 polish)
pub(crate) fn recapture_diff(app: &AppHandle, session_id: &str) {
    let working_dir: Option<String> = with_conn(app, |c| {
        c.query_row(
            "SELECT working_dir FROM sessions WHERE id = ?1",
            [session_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())
    })
    .ok()
    .flatten();
    let Some(dir) = working_dir else { return };
    let Ok(app_data) = app.path().app_data_dir() else { return };
    let sessions_dir = app_data.join("sessions").join(session_id);
    capture_session_diff(app, session_id, Path::new(&dir), &sessions_dir);
}

/// Whether any budget-based termination condition has tripped.
fn budget_exceeded(term: &Termination, elapsed_secs: u64, cost: f64, tokens: u64) -> bool {
    term.time_budget_secs.is_some_and(|s| elapsed_secs >= s)
        || term.cost_budget_usd.is_some_and(|c| cost >= c)
        || term.token_budget.is_some_and(|t| tokens >= t)
}

/// Run one leaf step (command/gate/agent). Creates + finishes its own step_run
/// row and emits running/final `run:step` events. `agent_run` must be provided
/// for agent steps (the caller owns session/prompt decisions).
/// Identity a leaf step can read from its environment: which session/step/round
/// it belongs to, and the app data dir. Lets a gate find its session without
/// guessing from the worktree path or opening the DB. (#31)
fn loop_env(ctx: &Ctx<'_>, step: &Step, iteration: i64) -> Vec<(String, String)> {
    let mut v = vec![
        ("LOOP_SESSION_ID".to_string(), ctx.session_id.to_string()),
        ("LOOP_STEP_NAME".to_string(), step.name.clone()),
        ("LOOP_ROUND".to_string(), iteration.to_string()),
    ];
    if let Some(app_dir) = ctx.sessions_dir.parent() {
        v.push(("LOOP_APP_DIR".to_string(), app_dir.to_string_lossy().into_owned()));
    }
    v
}

/// The outcome of a `wait` checkpoint once the dev has acted — the pure decision,
/// separate from the I/O around it. (arch-H2)
struct WaitDecision {
    /// Resulting step status: "passed" (approve) or "failed" (revise / cancel).
    status: &'static str,
    /// Feedback fed back as `{{gate_output}}` when the dev requested changes.
    captured: String,
    /// Steering text to expose to later agent steps as `{{guidance}}` (if typed).
    steer: Option<String>,
    /// `(approved, text)` to persist on the step run; `None` when cancelled.
    note: Option<(bool, String)>,
}

/// Turn a checkpoint's inputs into its outcome. Cancel → failed (no note).
/// Approve → passed. Request-changes → failed, with the typed feedback as the
/// output a loop phase re-runs its agent against. (arch-H2)
fn wait_decision(cancelled: bool, approved: bool, guidance: Option<String>) -> WaitDecision {
    if cancelled {
        return WaitDecision { status: "failed", captured: String::new(), steer: None, note: None };
    }
    let note = Some((approved, guidance.clone().unwrap_or_default()));
    if approved {
        WaitDecision { status: "passed", captured: String::new(), steer: guidance, note }
    } else {
        WaitDecision {
            status: "failed",
            captured: guidance.clone().unwrap_or_else(|| "Please revise.".into()),
            steer: guidance,
            note,
        }
    }
}

/// A command step with the `LOOP_*` identity folded into its env (authoritative,
/// so a recipe can't shadow it). (#31)
fn with_loop_env(cmd: &CommandStep, env: &[(String, String)]) -> CommandStep {
    let mut c = cmd.clone();
    for (k, v) in env {
        c.env.insert(k.clone(), v.clone());
    }
    c
}

/// Rewrite `.loop/session.json` from the DB so a later step (or the agent) can
/// read the session's own facts without touching the internal schema. Best
/// effort — never fails a step. (#31)
fn write_session_facts(ctx: &Ctx<'_>) {
    let facts = with_conn(ctx.app, |c| session::session_facts(c, ctx.session_id));
    if let Ok(facts) = facts {
        if let Ok(json) = serde_json::to_string_pretty(&facts) {
            let dir = ctx.default_cwd.join(".loop");
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("session.json"), json);
        }
    }
}

async fn exec_step(
    ctx: &Ctx<'_>,
    step: &Step,
    step_index: usize,
    iteration: i64,
    agent_run: Option<&AgentRun<'_>>,
) -> Result<StepOutcome, String> {
    let kind = kind_name(&step.kind);
    let step_run_id = with_conn(ctx.app, |c| {
        session::start_step_run(c, ctx.session_id, step_index as i64, iteration, &step.name, kind, &step.id)
    })?;
    emit_step(ctx, &step_run_id, step_index, iteration, &step.name, kind, "running", None);

    let log_path = ctx.sessions_dir.join(format!("{step_run_id}.log"));
    let log_str = || log_path.to_string_lossy().into_owned();

    let mut outcome = StepOutcome {
        status: "skipped".into(),
        captured: String::new(),
        cost_usd: 0.0,
        tokens: 0,
    };
    let mut exit_code: Option<i32> = None;
    let mut log_ref: Option<String> = None;
    // (#31) Identity every leaf step can read from its environment.
    let lenv = loop_env(ctx, step, iteration);

    match &step.kind {
        StepKind::Command(cmd) => {
            let cmd = with_loop_env(cmd, &lenv);
            let o = executor::run_command(ctx.app, ctx.session_id, &step_run_id, &cmd, ctx.default_cwd, &log_path, ctx.cancel)
                .await
                .map_err(|e| e.to_string())?;
            outcome.status = pass_fail(o.passed);
            outcome.captured = o.captured;
            exit_code = o.exit_code;
            log_ref = Some(log_str());
        }
        StepKind::Gate(g) => match &g.source {
            GateSource::Command(cmd) => {
                let cmd = with_loop_env(cmd, &lenv);
                let o = executor::run_command(ctx.app, ctx.session_id, &step_run_id, &cmd, ctx.default_cwd, &log_path, ctx.cancel)
                    .await
                    .map_err(|e| e.to_string())?;
                outcome.status = pass_fail(o.passed);
                outcome.captured = o.captured;
                exit_code = o.exit_code;
                log_ref = Some(log_str());
            }
            GateSource::GitlabMr(m) => {
                let ev = effective_vars(ctx.default_cwd, ctx.vars);
                let project = substitute(&m.project, &ev);
                let mr_raw = substitute(&m.mr_iid, &ev);
                let mr_iid: i64 = mr_raw
                    .trim()
                    .trim_start_matches('!')
                    .parse()
                    .map_err(|_| format!("MR gate: invalid mr_iid '{mr_raw}'"))?;
                let (passed, captured) = crate::gitlab::poll_mr_gate(
                    ctx.app,
                    ctx.session_id,
                    &step_run_id,
                    &project,
                    mr_iid,
                    m.poll_secs,
                    m.timeout_secs,
                    m.require_threads_resolved,
                    m.manual_ok,
                    ctx.cancel,
                    &log_path,
                )
                .await?;
                outcome.status = pass_fail(passed);
                outcome.captured = captured;
                log_ref = Some(log_str());
            }
        },
        StepKind::Agent(a) => match ctx.def.roles.iter().find(|r| r.id == a.role_id) {
            Some(role) => {
                // Fall back to a fresh, non-resumed session if the caller didn't supply one
                // (e.g. agent children of a parallel block). Apply variable substitution.
                let fresh = Uuid::new_v4().to_string();
                let fallback_prompt = substitute(&a.prompt, &effective_vars(ctx.default_cwd, ctx.vars));
                let default_run = AgentRun {
                    claude_session: &fresh,
                    resume: false,
                    prompt: &fallback_prompt,
                };
                let picked = agent_run.unwrap_or(&default_run);
                // Fold in any steering text from a wait checkpoint.
                let guidance = ctx.guidance.lock().map(|g| g.clone()).unwrap_or_default();
                let steered_prompt = picked.prompt.replace("{{guidance}}", &guidance);
                let run = &AgentRun {
                    claude_session: picked.claude_session,
                    resume: picked.resume,
                    prompt: &steered_prompt,
                };
                // Inject project knowledge + (if the role is an expert) the
                // expert's prompt and memory into the system prompt.
                let role_id = a.role_id.clone();
                // Query = the (already task-substituted) prompt, plus any
                // `.loop/context.txt` an earlier step wrote (issue title, labels,
                // touched modules) so retrieval sees task-specific words even when
                // {{task}} is just an id. (#23)
                let mut query = run.prompt.to_string();
                if let Ok(extra) = std::fs::read_to_string(ctx.default_cwd.join(".loop").join("context.txt")) {
                    query.push(' ');
                    query.push_str(&extra);
                }
                let kn_text = with_conn(ctx.app, |c| {
                    let proj = knowledge::retrieve(c, ctx.project, &query, 5)?;
                    let mut text = knowledge::format_for_prompt(&proj).unwrap_or_default();
                    if let Some(expert) = crate::experts::context_for(c, ctx.repo_id, &role_id, &query) {
                        if !text.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(&expert);
                    }
                    Ok(if text.trim().is_empty() { None } else { Some(text) })
                })?;
                let o = agent::run_agent(
                    ctx.app,
                    ctx.session_id,
                    &step_run_id,
                    a,
                    role,
                    ctx.default_cwd,
                    ctx.def.default_model.as_deref(),
                    &log_path,
                    run,
                    kn_text.as_deref(),
                    &lenv,
                    ctx.cancel,
                )
                .await
                .map_err(|e| e.to_string())?;
                with_conn(ctx.app, |c| {
                    session::set_agent_session_id(c, ctx.session_id, &o.session_id)
                })?;
                outcome.status = pass_fail(o.passed);
                outcome.cost_usd = o.cost_usd;
                outcome.tokens = o.tokens;
                exit_code = o.exit_code;
                log_ref = Some(log_str());
                // (L1) Agents don't emit gate output; if one FAILS inside a loop,
                // give the retry something concrete to feed back instead of the
                // generic "checks did not pass".
                if !o.passed {
                    outcome.captured = format!(
                        "The '{}' agent step did not complete successfully (exit {}). See its step log.",
                        step.name,
                        o.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".into())
                    );
                }
            }
            None => outcome.status = "failed".into(),
        },
        StepKind::Wait(w) => {
            // Pause until the dev continues (optionally with steering text).
            let sig = Arc::new(WaitSignal {
                notify: tokio::sync::Notify::new(),
                guidance: Mutex::new(None),
                approved: Mutex::new(None),
            });
            ctx.app
                .state::<Waits>()
                .0
                .lock()
                .map_err(|e| e.to_string())?
                .insert(ctx.session_id.to_string(), sig.clone());

            if let Some(msg) = &w.message {
                let _ = ctx.app.emit(
                    "run:log",
                    executor::LogEvent {
                        session_id: ctx.session_id.to_string(),
                        step_run_id: step_run_id.clone(),
                        stream: "agent",
                        line: format!("[checkpoint] {msg}"),
                    },
                );
            }
            // (#1) Refresh the session diff so the changes so far are visible in
            // the Changes view while you review at the checkpoint.
            capture_session_diff(ctx.app, ctx.session_id, ctx.default_cwd, ctx.sessions_dir);
            with_conn(ctx.app, |c| session::set_status(c, ctx.session_id, "waiting"))?;
            emit_status(ctx.app, ctx.session_id, "waiting");

            sig.notify.notified().await;

            // (arch-H1) Take back ownership of the agent thread before resuming:
            // block until any in-flight checkpoint chat turn finishes, so the loop
            // never `--resume`s the same claude session a chat turn still holds.
            {
                let lock = agent_lock(ctx.app, ctx.session_id);
                let _owned = lock.lock().await;
            }

            ctx.app
                .state::<Waits>()
                .0
                .lock()
                .map_err(|e| e.to_string())?
                .remove(ctx.session_id);

            // (#32) Woken by stop_session → end the checkpoint without approving.
            // drive's cancel check then marks the session cancelled; no later step
            // runs. Otherwise apply the dev's decision.
            let cancelled = ctx.cancel.load(Ordering::Relaxed);
            let guidance_text = sig.guidance.lock().ok().and_then(|mut g| g.take());
            let approved = sig.approved.lock().ok().and_then(|a| *a).unwrap_or(true);
            let decision = wait_decision(cancelled, approved, guidance_text);

            if let Some(text) = &decision.steer {
                if let Ok(mut gv) = ctx.guidance.lock() {
                    *gv = text.clone();
                }
            }
            if let Some((note_approved, note_text)) = &decision.note {
                // (#31) Keep what the dev typed + their decision on this step run.
                let _ = with_conn(ctx.app, |c| {
                    session::set_step_note(c, &step_run_id, Some(*note_approved), note_text)
                });
            }
            if !cancelled {
                with_conn(ctx.app, |c| session::set_status(c, ctx.session_id, "running"))?;
                emit_status(ctx.app, ctx.session_id, "running");
            }
            outcome.status = decision.status.into();
            outcome.captured = decision.captured;
        }
        // Containers (loop/parallel) are run by exec_loop/exec_parallel, not here.
        StepKind::Loop(_) | StepKind::Parallel(_) => outcome.status = "skipped".into(),
    }

    with_conn(ctx.app, |c| {
        session::finish_step_run(
            c,
            &step_run_id,
            &outcome.status,
            exit_code,
            log_ref.as_deref(),
            outcome.cost_usd,
            outcome.tokens,
        )
    })?;
    emit_step(ctx, &step_run_id, step_index, iteration, &step.name, kind, &outcome.status, exit_code);

    // Pick up anything the step dropped in `.loop/artifacts/` (#29). Best-effort.
    let _ = with_conn(ctx.app, |c| {
        crate::artifacts::capture(c, ctx.session_id, &step_run_id, ctx.default_cwd, ctx.sessions_dir);
        Ok(())
    });
    // (#33) A step can set the session title via .loop/title.txt (first line).
    if let Ok(t) = std::fs::read_to_string(ctx.default_cwd.join(".loop").join("title.txt")) {
        let t = t.lines().next().unwrap_or("").trim().to_string();
        if !t.is_empty() {
            let _ = with_conn(ctx.app, |c| session::set_title(c, ctx.session_id, &t));
        }
    }

    // (#31) Refresh the session facts file now this step is recorded, so the
    // next step (or the agent) reads an up-to-date `.loop/session.json`.
    write_session_facts(ctx);

    Ok(outcome)
}

type BoxFut<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What an agent child needs for one iteration: its `claude` session, whether to
/// resume it, and the fully-built prompt. `run_loop` decides these; the driver
/// runs them. (arch-H2)
pub(crate) struct AgentRunSpec {
    pub claude_session: String,
    pub resume: bool,
    pub prompt: String,
}

/// The side effects `run_loop` needs, behind a seam so the loop's control logic
/// (iterate / budget / STOP / feedback / checkpoint) is unit-testable against a
/// fake, without a Tauri `AppHandle`. (arch-H2)
trait LoopDriver {
    /// Run one child of the loop. `agent` is `Some` for agent children.
    fn run_child<'a>(
        &'a mut self,
        child: &'a Step,
        ci: usize,
        iteration: i64,
        agent: Option<AgentRunSpec>,
    ) -> BoxFut<'a, Result<StepOutcome, String>>;
    /// Whether the run has been asked to stop.
    fn cancelled(&self) -> bool;
    /// Consume a `.loop/STOP` sentinel if present (recording it); `true` if it was.
    fn take_stop(&mut self) -> bool;
    /// Persist the loop checkpoint for crash-resume.
    fn checkpoint(&mut self, step_index: usize, state: &LoopResume);
    /// Wall-clock seconds spent in this loop (incl. time before a resume).
    fn elapsed_secs(&self) -> u64;
    /// Substitution vars for building agent prompts (`.loop/vars.env` + launch).
    fn vars(&self) -> BTreeMap<String, String>;
}

/// The loop control flow: repeat the children until every step passes, a
/// termination condition trips, the run is cancelled, or `.loop/STOP` appears.
/// All I/O is delegated to `driver`, so this is the pure, testable core. (arch-H2)
async fn run_loop<D: LoopDriver>(
    driver: &mut D,
    loop_step: &LoopStep,
    step_index: usize,
    resume: Option<LoopResume>,
) -> Result<bool, String> {
    let term = &loop_step.termination;
    let max = term.max_iterations.unwrap_or(u32::MAX);

    // Restore (or start) the loop state: iteration, per-child claude threads,
    // which children have run (→ feedback prompt), accumulated budget.
    let r = resume.unwrap_or_default();
    let mut agent_sessions: HashMap<String, String> = r.agent_sessions.into_iter().collect();
    let mut used: HashSet<String> = r.used.into_iter().collect();
    let mut total_cost = r.cost_usd;
    let mut total_tokens = r.tokens;
    let mut last_gate_output = r.last_gate_output;
    let mut iteration: u32 = r.iteration;

    loop {
        iteration += 1;
        if iteration > max {
            return Ok(false); // exhausted without the gate passing
        }
        if driver.cancelled() {
            return Ok(false); // cancelled; run_pipeline marks the session
        }
        // (H4) Stop BEFORE paying for another iteration if a budget already
        // tripped — the post-iteration check only catches it after spending.
        // Skip on the first iteration so a fresh loop always runs once.
        if iteration > 1 && budget_exceeded(term, driver.elapsed_secs(), total_cost, total_tokens) {
            return Ok(false);
        }
        // (#18) An agent can end the loop early via `.loop/STOP`; the driver
        // consumes + records it (#14/M6). The loop ends as not-passed.
        if driver.take_stop() {
            return Ok(false);
        }

        // Run children in order. (#13) The iteration fails on the FIRST failing
        // step — we stop there and feed its output back — rather than letting a
        // later gate's pass mask an earlier failure.
        let vars = driver.vars();
        let mut iter_ok = true;
        for (ci, child) in loop_step.steps.iter().enumerate() {
            let agent = if let StepKind::Agent(a) = &child.kind {
                // Stable claude session per agent child so retries resume context.
                let csess = agent_sessions
                    .entry(child.id.clone())
                    .or_insert_with(|| Uuid::new_v4().to_string())
                    .clone();
                let resume = used.contains(&child.id);
                let prompt = if resume {
                    feedback_prompt(loop_step.feedback_prompt.as_deref(), &last_gate_output)
                } else {
                    substitute(&a.prompt, &vars)
                };
                used.insert(child.id.clone());
                Some(AgentRunSpec { claude_session: csess, resume, prompt })
            } else {
                None
            };
            let outcome = driver.run_child(child, ci, iteration as i64, agent).await?;
            total_cost += outcome.cost_usd;
            total_tokens += outcome.tokens;
            if outcome.status != "passed" {
                iter_ok = false;
                // Feed the failing step's output back (gates carry output; agents don't).
                if !outcome.captured.trim().is_empty() {
                    last_gate_output = outcome.captured.clone();
                }
                break;
            }
        }

        // The iteration succeeds only if every step passed (so every gate, in
        // order, passed). A loop with no gate therefore ends after one clean pass.
        if iter_ok {
            return Ok(true);
        }

        // Checkpoint after each completed iteration so a crash resumes at the
        // next iteration with the same agent threads + budget.
        driver.checkpoint(
            step_index,
            &LoopResume {
                iteration,
                agent_sessions: agent_sessions.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
                used: used.iter().cloned().collect(),
                cost_usd: total_cost,
                tokens: total_tokens,
                last_gate_output: last_gate_output.clone(),
                elapsed_secs: driver.elapsed_secs(),
            },
        );

        // Budget-based termination (checked after a full iteration).
        if budget_exceeded(term, driver.elapsed_secs(), total_cost, total_tokens) {
            return Ok(false);
        }
    }
}

/// The production `LoopDriver`: runs children through `exec_step`/`exec_parallel`
/// and performs the loop's real I/O (STOP file, checkpoint persistence, time).
struct RealLoopDriver<'c> {
    ctx: &'c Ctx<'c>,
    start: Instant,
    prior_elapsed: u64,
}

impl<'c> LoopDriver for RealLoopDriver<'c> {
    fn run_child<'a>(
        &'a mut self,
        child: &'a Step,
        ci: usize,
        iteration: i64,
        agent: Option<AgentRunSpec>,
    ) -> BoxFut<'a, Result<StepOutcome, String>> {
        Box::pin(async move {
            match &child.kind {
                StepKind::Parallel(p) => {
                    exec_parallel(self.ctx, &child.name, &child.id, p, ci, iteration).await
                }
                _ => {
                    let run = agent.as_ref().map(|s| AgentRun {
                        claude_session: &s.claude_session,
                        resume: s.resume,
                        prompt: &s.prompt,
                    });
                    exec_step(self.ctx, child, ci, iteration, run.as_ref()).await
                }
            }
        })
    }

    fn cancelled(&self) -> bool {
        self.ctx.cancel.load(Ordering::Relaxed)
    }

    fn take_stop(&mut self) -> bool {
        let stop_path = self.ctx.default_cwd.join(".loop").join("STOP");
        let Ok(stop) = std::fs::read_to_string(&stop_path) else {
            return false;
        };
        // (M6) Consume it, so it ends only THIS loop, not every later phase.
        let _ = std::fs::remove_file(&stop_path);
        let _ = self.ctx.app.emit(
            "run:log",
            executor::LogEvent {
                session_id: self.ctx.session_id.to_string(),
                step_run_id: self.ctx.session_id.to_string(),
                stream: "agent",
                line: format!("[loop stopped early] {}", stop.trim()),
            },
        );
        // (#14) Persist the reason as an artifact so it survives the run.
        let _ = std::fs::create_dir_all(self.ctx.sessions_dir);
        let p = self.ctx.sessions_dir.join("stop-reason.txt");
        if std::fs::write(&p, stop.trim()).is_ok() {
            let meta = serde_json::json!({ "title": "loop stopped early" }).to_string();
            let _ = with_conn(self.ctx.app, |c| {
                session::upsert_artifact(c, self.ctx.session_id, None, "text", &p.to_string_lossy(), Some(&meta))
            });
        }
        true
    }

    fn checkpoint(&mut self, step_index: usize, state: &LoopResume) {
        let cp = RunResume { step_index, loop_state: state.clone() };
        if let Ok(j) = serde_json::to_string(&cp) {
            let _ = with_conn(self.ctx.app, |c| session::set_resume_state(c, self.ctx.session_id, Some(&j)));
        }
    }

    fn elapsed_secs(&self) -> u64 {
        self.prior_elapsed + self.start.elapsed().as_secs()
    }

    fn vars(&self) -> BTreeMap<String, String> {
        effective_vars(self.ctx.default_cwd, self.ctx.vars)
    }
}

/// Run a loop step: repeat children until the gate passes or a termination
/// condition trips. Returns whether the loop succeeded (gate passed).
async fn exec_loop(
    ctx: &Ctx<'_>,
    loop_step: &LoopStep,
    step_index: usize,
    resume: Option<LoopResume>,
) -> Result<bool, String> {
    // (M4) Seconds already spent before this resume, so `time_budget` isn't reset.
    let prior_elapsed = resume.as_ref().map(|r| r.elapsed_secs).unwrap_or(0);
    let mut driver = RealLoopDriver { ctx, start: Instant::now(), prior_elapsed };
    run_loop(&mut driver, loop_step, step_index, resume).await
}

/// Run a parallel step: its children execute concurrently (fan-out of experts).
/// Passes when every child passes. Agent children each get a fresh session.
async fn exec_parallel(
    ctx: &Ctx<'_>,
    name: &str,
    step_id: &str,
    parallel: &ParallelStep,
    step_index: usize,
    iteration: i64,
) -> Result<StepOutcome, String> {
    let step_run_id = with_conn(ctx.app, |c| {
        session::start_step_run(c, ctx.session_id, step_index as i64, iteration, name, "parallel", step_id)
    })?;
    emit_step(ctx, &step_run_id, step_index, iteration, name, "parallel", "running", None);

    // Fan out: run every child concurrently. Agent/command subprocesses run in
    // real parallel; the async layer just multiplexes their I/O.
    let futures = parallel
        .steps
        .iter()
        .enumerate()
        .map(|(ci, child)| exec_step(ctx, child, ci, iteration, None));
    let results = futures::future::join_all(futures).await;

    let mut passed = true;
    let mut cost_usd = 0.0;
    let mut tokens = 0u64;
    for r in results {
        let o = r?;
        if o.status != "passed" {
            passed = false;
        }
        cost_usd += o.cost_usd;
        tokens += o.tokens;
    }

    // Container row stores 0 spend; the children's leaf rows already carry it,
    // so the session total (SUM of leaves) isn't double-counted.
    with_conn(ctx.app, |c| {
        session::finish_step_run(c, &step_run_id, &pass_fail(passed), None, None, 0.0, 0)
    })?;
    emit_step(ctx, &step_run_id, step_index, iteration, name, "parallel", &pass_fail(passed), None);

    Ok(StepOutcome {
        status: pass_fail(passed),
        captured: String::new(),
        cost_usd,
        tokens,
    })
}

fn emit_step(
    ctx: &Ctx,
    step_run_id: &str,
    step_index: usize,
    iteration: i64,
    name: &str,
    kind: &'static str,
    status: &str,
    exit_code: Option<i32>,
) {
    let _ = ctx.app.emit(
        "run:step",
        StepEvent {
            session_id: ctx.session_id.to_string(),
            step_run_id: step_run_id.to_string(),
            step_index,
            iteration,
            name: name.to_string(),
            kind,
            status: status.to_string(),
            exit_code,
        },
    );
}

/// Launch a saved pipeline in the background; returns the new session id as
/// soon as the session row exists (execution continues asynchronously).
#[tauri::command]
pub async fn run_pipeline(
    app: AppHandle,
    pipeline_id: String,
    task: Option<String>,
) -> Result<String, String> {
    let mut vars = BTreeMap::new();
    if let Some(t) = task.filter(|t| !t.trim().is_empty()) {
        vars.insert("task".to_string(), t);
    }
    spawn_session(app, pipeline_id, vars).await
}

/// Start a session in the background (worktree-isolated) with the given launch
/// variables, returning its id as soon as the row exists. Shared by the UI
/// (`run_pipeline`) and the MCP `sessions_start` tool.
pub(crate) async fn spawn_session(
    app: AppHandle,
    pipeline_id: String,
    vars: BTreeMap<String, String>,
) -> Result<String, String> {
    let opts = RunOpts { worktree: true, vars };
    let (tx, rx) = oneshot::channel();
    tauri::async_runtime::spawn(run_session(app, pipeline_id, opts, Some(tx)));
    rx.await.map_err(|_| "failed to start session".to_string())
}

/// Launch one session per title, each with `{{task}}` bound to its title and
/// (optionally) an isolated git worktree. `max_parallel` caps concurrency.
#[tauri::command]
pub fn launch_batch(
    app: AppHandle,
    pipeline_id: String,
    titles: Vec<String>,
    max_parallel: usize,
    worktree: bool,
) -> Result<usize, String> {
    let sem = Arc::new(Semaphore::new(max_parallel.max(1)));
    let count = titles.len();
    for title in titles {
        let app = app.clone();
        let pid = pipeline_id.clone();
        let sem = sem.clone();
        tauri::async_runtime::spawn(async move {
            // Wait for a concurrency slot before creating/running the session.
            let _permit = sem.acquire_owned().await;
            let mut vars = BTreeMap::new();
            vars.insert("task".to_string(), title);
            let opts = RunOpts { worktree, vars };
            let _ = run_session(app, pid, opts, None).await;
        });
    }
    Ok(count)
}

/// Create a session row and execute the pipeline. Used both foreground
/// (via oneshot id handoff) and as a spawned background task.
pub(crate) async fn run_session(
    app: AppHandle,
    pipeline_id: String,
    opts: RunOpts,
    id_tx: Option<oneshot::Sender<String>>,
) -> Result<String, String> {
    // (#27) Refresh pipelines from their recipe files first, so a run never
    // silently uses a stale imported copy. A file that doesn't parse is skipped
    // by import_dir, so we fall back to the last-good stored copy.
    let recipes_folder = crate::recipes::resolve_recipes_dir(&app);
    let old_json = with_conn(&app, |c| {
        Ok(serde_json::to_string(&pipeline::fetch(c, &pipeline_id)?.definition).unwrap_or_default())
    })?;
    let def = with_conn(&app, |c| {
        let _ = crate::recipes::import_all(c, &recipes_folder);
        Ok(pipeline::fetch(c, &pipeline_id)?.definition)
    })?;
    let snapshot = serde_json::to_string(&def).map_err(|e| e.to_string())?;
    let was_stale = snapshot != old_json;
    // Base repo: the recipe's explicit working_dir, else the loop's own repo
    // (multi-repo 2b), else the last-used repo configured in Settings.
    let (pipeline_repo_path, configured_repo) = with_conn(&app, |c| {
        let prp = pipeline::repo_id_of(c, &pipeline_id).and_then(|rid| crate::repos::path_for(c, &rid));
        Ok((prp, crate::settings::get(c, crate::settings::REPO_PATH)))
    })?;
    let base_cwd = def
        .working_dir
        .clone()
        .filter(|d| !d.trim().is_empty())
        .or(pipeline_repo_path)
        .or(configured_repo)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());

    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;

    // Optionally isolate this session in its own worktree + branch.
    // Worktree root: the configured setting (#3), else `<app-data>/worktrees`.
    let worktree_root = with_conn(&app, |c| Ok(crate::settings::get(c, crate::settings::WORKTREE_ROOT)))?
        .map(PathBuf::from)
        .unwrap_or_else(|| app_data.join("worktrees"));
    let mut default_cwd = base_cwd.clone();
    if opts.worktree && git::is_repo(&base_cwd) {
        let wt_id = Uuid::new_v4().to_string();
        let wt_path = worktree_root.join(&wt_id);
        let _ = std::fs::create_dir_all(wt_path.parent().unwrap());
        let branch = format!("loop/{}", &wt_id[..8]);
        // Branch from the recipe's base_ref (#19), else the remote's default
        // branch (#30) — fetched first — so a session starts from clean upstream
        // rather than whatever the dev has checked out. Falls back to HEAD when
        // there's no remote.
        let start = match def.base_ref.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(r) => {
                git::fetch(&base_cwd);
                r.to_string()
            }
            None => {
                git::fetch(&base_cwd);
                git::remote_default_ref(&base_cwd).unwrap_or_else(|| "HEAD".to_string())
            }
        };
        match git::create_worktree(&base_cwd, &wt_path, &branch, &start) {
            Ok(()) => default_cwd = wt_path,
            Err(e) => eprintln!("worktree isolation unavailable, using base dir: {e}"),
        }
    }

    // The registered repo this session runs against (by its base path). (multi-repo 2a)
    let repo_id = with_conn(&app, |c| {
        Ok(crate::repos::id_for_path(c, &base_cwd.to_string_lossy()))
    })?;
    let session_id = with_conn(&app, |c| {
        session::create_session(
            c,
            Some(&pipeline_id),
            &snapshot,
            default_cwd.to_str(),
            repo_id.as_deref(),
        )
    })?;
    // (#27) Leave a visible sign when the run picked up edits that hadn't been
    // reloaded — the run uses the fresh copy, not the stale one it would have.
    if was_stale {
        let _ = app.emit(
            "run:log",
            executor::LogEvent {
                session_id: session_id.clone(),
                step_run_id: session_id.clone(),
                stream: "agent",
                line: "[recipe reloaded from file — the imported copy was out of date]".into(),
            },
        );
    }
    // Persist the run variables so the session can be resumed after a restart.
    let vars_json = serde_json::to_string(&opts.vars).unwrap_or_default();
    with_conn(&app, |c| session::set_run_vars(c, &session_id, &vars_json))?;
    if let Some(tx) = id_tx {
        let _ = tx.send(session_id.clone());
    }
    drive(app, session_id, def, default_cwd, opts.vars, 0, None, repo_id).await
}

/// The core execution loop, shared by fresh runs and resumes: run `def.steps`
/// from `start_index`, capture the session diff, and finalize the session.
#[allow(clippy::too_many_arguments)]
async fn drive(
    app: AppHandle,
    session_id: String,
    mut def: PipelineDefinition,
    default_cwd: PathBuf,
    vars: BTreeMap<String, String>,
    start_index: usize,
    resume: Option<RunResume>,
    repo_id: Option<String>,
) -> Result<String, String> {
    let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
    emit_status(&app, &session_id, "running");

    // (#20) Fill a role's model/permission from a matching expert when the recipe
    // left them unset (so expert model/permission are actually applied).
    with_conn(&app, |c| {
        for role in &mut def.roles {
            if let Some((model, perm, mcp)) = crate::experts::role_defaults(c, repo_id.as_deref(), &role.id) {
                if role.model.is_none() {
                    role.model = model;
                }
                if role.permission_mode.is_none() {
                    role.permission_mode = perm;
                }
                if role.mcp.is_none() {
                    role.mcp = mcp;
                }
            }
        }
        Ok(())
    })?;

    // Keep the machine awake for the duration of the run.
    let _awake = power::KeepAwake::acquire("loop-harness session");

    // Register a cancellation flag so stop_session can interrupt us.
    let cancel = Arc::new(AtomicBool::new(false));
    app.state::<Cancels>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .insert(session_id.clone(), cancel.clone());

    // Baseline for the session diff (M7): the commit the working dir starts at.
    let git_repo = git::is_repo(&default_cwd);
    let git_base = if git_repo { git::head_sha(&default_cwd) } else { None };
    // (M8) Keep the harness's scratch (`base.txt`, `session.json`, STOP, artifacts,
    // the facts file with absolute log paths) out of the agent's commits + the
    // untracked-file diff. A self-ignoring `.gitignore` works in any worktree.
    if git_repo {
        let loop_dir = default_cwd.join(".loop");
        let _ = std::fs::create_dir_all(&loop_dir);
        let _ = std::fs::write(loop_dir.join(".gitignore"), "*\n");
    }
    // Expose the base commit to recipes (the scope guard diffs against it, so it
    // also sees new/untracked files and already-committed changes). (#9/#19)
    if let Some(base) = &git_base {
        let loop_dir = default_cwd.join(".loop");
        let _ = std::fs::create_dir_all(&loop_dir);
        let _ = std::fs::write(loop_dir.join("base.txt"), base);
    }

    let sessions_dir = app_data.join("sessions").join(&session_id);
    // Knowledge is keyed by the session's repo (so it's scoped per repo): the
    // registered repo's path when known, else the recipe's working_dir. (2a)
    let repo_path = repo_id.as_deref().and_then(|rid| {
        with_conn(&app, |c| {
            Ok(c.query_row("SELECT path FROM repos WHERE id = ?1", [rid], |r| r.get::<_, String>(0)).ok())
        })
        .ok()
        .flatten()
    });
    let project = knowledge::project_key(repo_path.as_deref().or(def.working_dir.as_deref()));
    // Shared steering cell, registered so `steer_session` can nudge a live run. (#3)
    let guidance = Arc::new(Mutex::new(String::new()));
    app.state::<Steers>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .insert(session_id.clone(), guidance.clone());

    let ctx = Ctx {
        app: &app,
        session_id: &session_id,
        sessions_dir: &sessions_dir,
        default_cwd: &default_cwd,
        def: &def,
        cancel: &cancel,
        vars: &vars,
        project: &project,
        repo_id: repo_id.as_deref(),
        guidance: guidance.as_ref(),
    };

    // (#31) Seed `.loop/session.json` before the first step so an opening agent
    // step can already read the session's facts; exec_step refreshes it after.
    write_session_facts(&ctx);

    let mut overall_ok = true;
    let mut cancelled = false;
    // On a resume, steps before `start_index` already ran; continue from there.
    for (i, step) in def.steps.iter().enumerate().skip(start_index) {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        with_conn(&app, |c| session::set_current_step(c, &session_id, i as i64))?;

        let failed = match &step.kind {
            StepKind::Loop(l) => {
                // The loop gets a container step_run summarizing its result.
                let step_run_id = with_conn(&app, |c| {
                    session::start_step_run(c, &session_id, i as i64, 0, &step.name, "loop", &step.id)
                })?;
                emit_step(&ctx, &step_run_id, i, 0, &step.name, "loop", "running", None);
                // Apply the saved loop checkpoint only to the step we stopped on.
                let loop_resume = resume.as_ref().filter(|r| r.step_index == i).map(|r| r.loop_state.clone());
                let passed = exec_loop(&ctx, l, i, loop_resume).await?;
                // The loop is done; clear its checkpoint so later steps start clean.
                with_conn(&app, |c| session::set_resume_state(c, &session_id, None))?;
                // (#7) Remove loop scratch that recipes write (e.g. the scope guard).
                let _ = std::fs::remove_file(default_cwd.join(".loop").join("_changed.txt"));
                with_conn(&app, |c| {
                    session::finish_step_run(c, &step_run_id, &pass_fail(passed), None, None, 0.0, 0)
                })?;
                emit_step(&ctx, &step_run_id, i, 0, &step.name, "loop", &pass_fail(passed), None);
                !passed
            }
            StepKind::Agent(a) => {
                let csess = Uuid::new_v4().to_string();
                let prompt = substitute(&a.prompt, &effective_vars(&default_cwd, &vars));
                let run = AgentRun {
                    claude_session: &csess,
                    resume: false,
                    prompt: &prompt,
                };
                exec_step(&ctx, step, i, 0, Some(&run)).await?.status == "failed"
            }
            StepKind::Parallel(p) => {
                exec_parallel(&ctx, &step.name, &step.id, p, i, 0).await?.status == "failed"
            }
            _ => exec_step(&ctx, step, i, 0, None).await?.status == "failed",
        };

        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        if failed {
            overall_ok = false;
            break;
        }
    }

    // Capture the final session diff (tracked + untracked). Same single `diff`
    // artifact that checkpoints refresh.
    capture_session_diff(&app, &session_id, &default_cwd, &sessions_dir);

    // Deregister the cancellation flag + steer cell (keep-awake drops at return).
    app.state::<Cancels>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .remove(&session_id);
    if let Ok(mut s) = app.state::<Steers>().0.lock() {
        s.remove(&session_id);
    }

    let final_status = if cancelled {
        "cancelled"
    } else if overall_ok {
        "completed"
    } else {
        "failed"
    };
    with_conn(&app, |c| session::finish_session(c, &session_id, final_status))?;
    emit_status(&app, &session_id, final_status);

    Ok(session_id)
}

/// Resume an interrupted session from the step it stopped at, reusing its config
/// snapshot, working dir, and run variables. Agent steps start fresh `claude`
/// sessions but operate on the current (persisted) working-dir state.
#[tauri::command]
pub fn resume_session(app: AppHandle, session_id: String) -> Result<(), String> {
    let (status, snapshot_json, working_dir, current_step, vars_json, resume_json) =
        with_conn(&app, |c| session::load_for_resume(c, &session_id))?;
    if status != "interrupted" && status != "failed" {
        return Err(format!(
            "Only interrupted or failed sessions can be resumed (this one is '{status}')."
        ));
    }
    let def: PipelineDefinition =
        serde_json::from_str(&snapshot_json).map_err(|e| e.to_string())?;
    let vars: BTreeMap<String, String> = vars_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let resume: Option<RunResume> = resume_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok());
    let cwd = working_dir
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let start = current_step.max(0) as usize;
    let repo_id = session_repo_id(&app, &session_id)?;
    with_conn(&app, |c| session::set_status(c, &session_id, "running"))?;
    emit_status(&app, &session_id, "running");
    tauri::async_runtime::spawn(async move {
        let _ = drive(app, session_id, def, cwd, vars, start, resume, repo_id).await;
    });
    Ok(())
}

/// The registered repo id a session was launched against (from its row).
fn session_repo_id(app: &AppHandle, session_id: &str) -> Result<Option<String>, String> {
    with_conn(app, |c| {
        Ok(c.query_row("SELECT repo_id FROM sessions WHERE id = ?1", [session_id], |r| {
            r.get::<_, Option<String>>(0)
        })
        .ok()
        .flatten())
    })
}

/// Re-run a finished session from a given top-level phase onward: re-drive its
/// steps starting at `step_index`, fresh (no loop checkpoint), in the same
/// worktree + vars. Refuses while the session is live. (#10)
#[tauri::command]
pub fn rerun_from(app: AppHandle, session_id: String, step_index: usize) -> Result<(), String> {
    let (status, snapshot_json, working_dir, _current_step, vars_json, _resume_json) =
        with_conn(&app, |c| session::load_for_resume(c, &session_id))?;
    if status == "running" || status == "waiting" {
        return Err("Stop the session before re-running a phase.".into());
    }
    let def: PipelineDefinition =
        serde_json::from_str(&snapshot_json).map_err(|e| e.to_string())?;
    if step_index >= def.steps.len() {
        return Err("No such phase to re-run.".into());
    }
    let vars: BTreeMap<String, String> = vars_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let cwd = working_dir
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    // Clear any stale loop checkpoint so the re-run starts the phase clean.
    with_conn(&app, |c| session::set_resume_state(c, &session_id, None))?;
    let repo_id = session_repo_id(&app, &session_id)?;
    with_conn(&app, |c| session::set_status(c, &session_id, "running"))?;
    emit_status(&app, &session_id, "running");
    tauri::async_runtime::spawn(async move {
        let _ = drive(app, session_id, def, cwd, vars, step_index, None, repo_id).await;
    });
    Ok(())
}

fn emit_status(app: &AppHandle, session_id: &str, status: &str) {
    let _ = app.emit(
        "run:status",
        StatusEvent {
            session_id: session_id.to_string(),
            status: status.to_string(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_default_and_template() {
        let d = feedback_prompt(None, "tests failed: 2");
        assert!(d.contains("tests failed: 2"));
        let t = feedback_prompt(Some("Fix this:\n{{gate_output}}"), "boom");
        assert_eq!(t, "Fix this:\nboom");
        // Blank template falls back to the default.
        assert!(feedback_prompt(Some("  "), "x").contains("did not pass"));
    }

    #[test]
    fn substitutes_vars() {
        let mut vars = BTreeMap::new();
        vars.insert("task".to_string(), "fix issue #42".to_string());
        assert_eq!(
            substitute("Please {{task}} now", &vars),
            "Please fix issue #42 now"
        );
        // Unknown placeholders are left untouched.
        assert_eq!(substitute("{{missing}}", &vars), "{{missing}}");
    }

    #[test]
    fn resume_checkpoint_round_trips() {
        let mut sessions = BTreeMap::new();
        sessions.insert("p1s0".to_string(), "claude-abc".to_string());
        let cp = RunResume {
            step_index: 2,
            loop_state: LoopResume {
                iteration: 3,
                agent_sessions: sessions,
                used: vec!["p1s0".to_string()],
                cost_usd: 0.12,
                tokens: 3400,
                last_gate_output: "tests failed: assertion".to_string(),
                elapsed_secs: 42,
            },
        };
        let json = serde_json::to_string(&cp).unwrap();
        let back: RunResume = serde_json::from_str(&json).unwrap();
        assert_eq!(back.step_index, 2);
        assert_eq!(back.loop_state.iteration, 3);
        assert_eq!(back.loop_state.agent_sessions.get("p1s0").unwrap(), "claude-abc");
        assert_eq!(back.loop_state.tokens, 3400);
        assert!(back.loop_state.last_gate_output.contains("assertion"));
    }

    #[test]
    fn budget_termination() {
        let none = Termination {
            max_iterations: Some(10),
            time_budget_secs: None,
            cost_budget_usd: None,
            token_budget: None,
        };
        assert!(!budget_exceeded(&none, 9999, 9999.0, 9999));

        let time = Termination { time_budget_secs: Some(60), ..none.clone() };
        assert!(budget_exceeded(&time, 60, 0.0, 0));
        assert!(!budget_exceeded(&time, 59, 0.0, 0));

        let cost = Termination { cost_budget_usd: Some(5.0), ..none.clone() };
        assert!(budget_exceeded(&cost, 0, 5.0, 0));
        assert!(!budget_exceeded(&cost, 0, 4.99, 0));

        let tokens = Termination { token_budget: Some(1000), ..none.clone() };
        assert!(budget_exceeded(&tokens, 0, 0.0, 1000));
    }

    #[test]
    fn vars_env_overlaid_by_launch_vars() {
        let dir = std::env::temp_dir().join(format!("lh-vars-{}", Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".loop")).unwrap();
        std::fs::write(
            dir.join(".loop").join("vars.env"),
            "# a comment\nmr_iid = 42\nproject=\"group/repo\"\n\nblank_ignored\n",
        )
        .unwrap();

        let base = read_vars_env(&dir);
        assert_eq!(base.get("mr_iid").unwrap(), "42");
        assert_eq!(base.get("project").unwrap(), "group/repo"); // quotes trimmed
        assert!(!base.contains_key("blank_ignored")); // no '=' → skipped

        // Launch vars win on conflict; others merge.
        let mut launch = BTreeMap::new();
        launch.insert("mr_iid".to_string(), "99".to_string());
        launch.insert("task".to_string(), "do it".to_string());
        let eff = effective_vars(&dir, &launch);
        assert_eq!(eff.get("mr_iid").unwrap(), "99");
        assert_eq!(eff.get("project").unwrap(), "group/repo");
        assert_eq!(eff.get("task").unwrap(), "do it");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loop_env_is_authoritative_over_recipe_env() {
        let mut cmd = CommandStep {
            command: "true".into(),
            shell: Default::default(),
            cwd: None,
            env: Default::default(),
            success: crate::model::SuccessCriteria::ExitZero,
        };
        // A recipe that tries to set LOOP_SESSION_ID shouldn't be able to shadow it.
        cmd.env.insert("LOOP_SESSION_ID".into(), "spoofed".into());
        cmd.env.insert("KEEP".into(), "mine".into());
        let merged = with_loop_env(&cmd, &[("LOOP_SESSION_ID".into(), "real".into())]);
        assert_eq!(merged.env.get("LOOP_SESSION_ID").unwrap(), "real");
        assert_eq!(merged.env.get("KEEP").unwrap(), "mine");
    }

    #[test]
    fn wait_decision_cases() {
        // Cancelled → failed, nothing persisted/steered.
        let d = wait_decision(true, true, Some("ignored".into()));
        assert_eq!(d.status, "failed");
        assert!(d.note.is_none() && d.steer.is_none() && d.captured.is_empty());

        // Approve, with steering text → passed; steer + note carry the text.
        let d = wait_decision(false, true, Some("focus on tests".into()));
        assert_eq!(d.status, "passed");
        assert!(d.captured.is_empty());
        assert_eq!(d.steer.as_deref(), Some("focus on tests"));
        assert_eq!(d.note, Some((true, "focus on tests".into())));

        // Approve, no text → passed; note records the approval, no steer.
        let d = wait_decision(false, true, None);
        assert_eq!(d.status, "passed");
        assert_eq!(d.note, Some((true, String::new())));
        assert!(d.steer.is_none());

        // Request changes with feedback → failed; feedback becomes the output.
        let d = wait_decision(false, false, Some("tighten the copy".into()));
        assert_eq!(d.status, "failed");
        assert_eq!(d.captured, "tighten the copy");
        assert_eq!(d.note, Some((false, "tighten the copy".into())));

        // Request changes with no text → failed with a default feedback line.
        let d = wait_decision(false, false, None);
        assert_eq!(d.status, "failed");
        assert_eq!(d.captured, "Please revise.");
    }

    // ---- Loop engine control logic, via a fake driver (arch-H2) ----

    use crate::model::{AgentStep, CommandStep, SuccessCriteria};
    use std::collections::VecDeque;

    struct ChildCall {
        name: String,
        resume: Option<bool>,
        prompt: Option<String>,
    }

    #[derive(Default)]
    struct FakeDriver {
        scripted: VecDeque<StepOutcome>,
        cancelled: bool,
        stop: bool,
        elapsed: u64,
        checkpoints: Vec<LoopResume>,
        calls: Vec<ChildCall>,
    }

    impl LoopDriver for FakeDriver {
        fn run_child<'a>(
            &'a mut self,
            child: &'a Step,
            _ci: usize,
            _iteration: i64,
            agent: Option<AgentRunSpec>,
        ) -> BoxFut<'a, Result<StepOutcome, String>> {
            let out = self.scripted.pop_front().unwrap_or_else(|| oc("passed", "", 0.0));
            self.calls.push(ChildCall {
                name: child.name.clone(),
                resume: agent.as_ref().map(|a| a.resume),
                prompt: agent.map(|a| a.prompt),
            });
            Box::pin(async move { Ok(out) })
        }
        fn cancelled(&self) -> bool { self.cancelled }
        fn take_stop(&mut self) -> bool { self.stop }
        fn checkpoint(&mut self, _step_index: usize, state: &LoopResume) { self.checkpoints.push(state.clone()); }
        fn elapsed_secs(&self) -> u64 { self.elapsed }
        fn vars(&self) -> BTreeMap<String, String> { BTreeMap::new() }
    }

    fn oc(status: &str, captured: &str, cost: f64) -> StepOutcome {
        StepOutcome { status: status.into(), captured: captured.into(), cost_usd: cost, tokens: 0 }
    }
    fn agent(id: &str) -> Step {
        Step {
            id: id.into(),
            name: id.into(),
            kind: StepKind::Agent(AgentStep { role_id: id.into(), prompt: "do {{task}}".into(), cwd: None, add_dirs: vec![] }),
        }
    }
    fn gate(id: &str) -> Step {
        Step {
            id: id.into(),
            name: id.into(),
            kind: StepKind::Command(CommandStep {
                command: "test".into(),
                shell: Default::default(),
                cwd: None,
                env: Default::default(),
                success: SuccessCriteria::ExitZero,
            }),
        }
    }
    fn term(max: Option<u32>, cost: Option<f64>) -> Termination {
        Termination { max_iterations: max, time_budget_secs: None, cost_budget_usd: cost, token_budget: None }
    }
    fn lp(steps: Vec<Step>, term: Termination, feedback: Option<&str>) -> LoopStep {
        LoopStep { steps, gate_step_id: None, termination: term, feedback_prompt: feedback.map(str::to_string) }
    }

    #[tokio::test]
    async fn loop_passes_on_first_clean_iteration() {
        let mut d = FakeDriver { scripted: [oc("passed", "", 0.0), oc("passed", "", 0.0)].into(), ..Default::default() };
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(5), None), None);
        assert_eq!(run_loop(&mut d, &l, 0, None).await.unwrap(), true);
        assert_eq!(d.calls.len(), 2); // one iteration
        assert!(d.checkpoints.is_empty());
        assert_eq!(d.calls[0].resume, Some(false)); // first agent run is fresh
    }

    #[tokio::test]
    async fn loop_retries_until_gate_passes_and_feeds_output_back() {
        // iter1: agent ok, gate fails ("boom"); iter2: agent ok, gate ok.
        let mut d = FakeDriver {
            scripted: [oc("passed", "", 0.0), oc("failed", "boom", 0.0), oc("passed", "", 0.0), oc("passed", "", 0.0)].into(),
            ..Default::default()
        };
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(8), None), Some("Fix:\n{{gate_output}}"));
        assert_eq!(run_loop(&mut d, &l, 0, None).await.unwrap(), true);
        assert_eq!(d.calls.len(), 4); // two iterations
        assert_eq!(d.checkpoints.len(), 1); // one failed iteration checkpointed
        // iter2's agent (calls[2]) resumes its thread with the gate output fed back.
        assert_eq!(d.calls[2].resume, Some(true));
        assert!(d.calls[2].prompt.as_ref().unwrap().contains("boom"));
    }

    #[tokio::test]
    async fn loop_stops_at_max_iterations() {
        let mut d = FakeDriver {
            scripted: [oc("passed", "", 0.0), oc("failed", "x", 0.0), oc("passed", "", 0.0), oc("failed", "x", 0.0)].into(),
            ..Default::default()
        };
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(2), None), None);
        assert_eq!(run_loop(&mut d, &l, 0, None).await.unwrap(), false);
        assert_eq!(d.calls.len(), 4); // exactly 2 iterations, then iteration 3 > max → stop
    }

    #[tokio::test]
    async fn loop_stops_when_cost_budget_trips() {
        let mut d = FakeDriver {
            scripted: [oc("passed", "", 3.0), oc("failed", "x", 3.0), oc("passed", "", 0.0), oc("passed", "", 0.0)].into(),
            ..Default::default()
        };
        // $6 spent in iter1 ≥ $5 cap → stop after the iteration, never run iter2.
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(10), Some(5.0)), None);
        assert_eq!(run_loop(&mut d, &l, 0, None).await.unwrap(), false);
        assert_eq!(d.calls.len(), 2);
    }

    #[tokio::test]
    async fn loop_stops_on_stop_sentinel() {
        let mut d = FakeDriver { stop: true, ..Default::default() };
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(5), None), None);
        assert_eq!(run_loop(&mut d, &l, 0, None).await.unwrap(), false);
        assert!(d.calls.is_empty()); // bailed before running any child
    }

    #[tokio::test]
    async fn loop_resumes_from_checkpoint() {
        // Restored state: already on iteration 1, coder thread used → it resumes.
        let resume = LoopResume {
            iteration: 1,
            agent_sessions: [("coder".to_string(), "claude-xyz".to_string())].into(),
            used: vec!["coder".to_string()],
            cost_usd: 0.0,
            tokens: 0,
            last_gate_output: "prev failure".to_string(),
            elapsed_secs: 0,
        };
        let mut d = FakeDriver { scripted: [oc("passed", "", 0.0), oc("passed", "", 0.0)].into(), ..Default::default() };
        let l = lp(vec![agent("coder"), gate("tests")], term(Some(8), None), Some("{{gate_output}}"));
        assert_eq!(run_loop(&mut d, &l, 0, Some(resume)).await.unwrap(), true);
        // The restored coder resumes (not a fresh thread) and carries prior output.
        assert_eq!(d.calls[0].resume, Some(true));
        assert!(d.calls[0].prompt.as_ref().unwrap().contains("prev failure"));
    }
}
