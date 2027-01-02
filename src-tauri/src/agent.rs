//! Agent driver: invokes the installed `claude` CLI in headless mode.
//!
//! Billing uses the user's Claude subscription/enterprise login — we drive the
//! same `claude` binary they logged into, and explicitly strip
//! `ANTHROPIC_API_KEY` from the child env so a stray key can't silently switch
//! the run to API pricing. We own the session id up front (`--session-id`),
//! stream `stream-json` events to the UI as `run:log` lines, mirror a readable
//! transcript to the step log file, and detect success from the final `result`.

use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;

use crate::executor::LogEvent;
use crate::model::{AgentRole, AgentStep, PermissionMode};

/// A live partial delta (streamed token text or reasoning) during a turn.
#[derive(Clone, Serialize)]
pub struct StreamDelta {
    pub session_id: String,
    pub step_run_id: String,
    pub kind: &'static str, // "text" | "thinking"
    pub delta: String,
}

pub struct AgentOutcome {
    pub passed: bool,
    /// The claude session id used (so the loop engine can `--resume` it).
    pub session_id: String,
    pub exit_code: Option<i32>,
    /// Reported cost / token usage from the final `result` event (for loop budgets).
    pub cost_usd: f64,
    pub tokens: u64,
}

/// How to invoke the agent for one run: which claude session, whether to resume
/// it (vs create it), and the prompt to send.
pub struct AgentRun<'a> {
    pub claude_session: &'a str,
    pub resume: bool,
    pub prompt: &'a str,
}

#[derive(Serialize)]
pub struct ClaudeStatus {
    pub installed: bool,
    pub version: Option<String>,
}

fn permission_flag(mode: &PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Default => "default",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::BypassPermissions => "bypassPermissions",
    }
}

/// Build the `claude` argument vector. The prompt is NOT included here — it is
/// written to stdin to avoid any clash with variadic flags.
fn build_args(
    step: &AgentStep,
    role: &AgentRole,
    session_id: &str,
    resume: bool,
    default_model: Option<&str>,
    system_prompt: Option<&str>,
    mcp_config: Option<&Path>,
) -> Vec<String> {
    // First run creates the session with our chosen id; later loop iterations
    // resume it so the agent keeps its full conversation context.
    let (session_flag, session_val) = if resume {
        ("--resume", session_id)
    } else {
        ("--session-id", session_id)
    };
    let mut args: Vec<String> = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        session_flag.into(),
        session_val.to_string(),
        "--permission-mode".into(),
        permission_flag(&role.permission_mode.clone().unwrap_or_default()).to_string(),
    ];

    if let Some(model) = role.model.as_deref().or(default_model) {
        if !model.is_empty() {
            args.push("--model".into());
            args.push(model.to_string());
        }
    }
    if let Some(effort) = role.effort.as_deref() {
        if !effort.is_empty() {
            args.push("--effort".into());
            args.push(effort.to_string());
        }
    }
    if !role.allowed_tools.is_empty() {
        args.push("--allowedTools".into());
        args.push(role.allowed_tools.join(","));
    }
    if !role.disallowed_tools.is_empty() {
        args.push("--disallowedTools".into());
        args.push(role.disallowed_tools.join(","));
    }
    if let Some(sp) = system_prompt {
        if !sp.is_empty() {
            args.push("--append-system-prompt".into());
            args.push(sp.to_string());
        }
    }
    for dir in &step.add_dirs {
        args.push("--add-dir".into());
        args.push(dir.clone());
    }
    // (#28) Restrict MCP servers to the role's filtered config; strict mode stops
    // the CLI from also loading the user's full set.
    if let Some(cfg) = mcp_config {
        args.push("--mcp-config".into());
        args.push(cfg.to_string_lossy().into_owned());
        args.push("--strict-mcp-config".into());
    }
    args
}

/// Turn one stream-json event into a readable `(kind, text)` line, or `None`
/// for events we don't surface (init, partial token deltas, tool results).
fn humanize(v: &Value) -> Option<(&'static str, String)> {
    match v.get("type")?.as_str()? {
        "assistant" => {
            let content = v.get("message")?.get("content")?.as_array()?;
            let mut parts = Vec::new();
            for c in content {
                match c.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = c.get("text").and_then(Value::as_str) {
                            if !t.trim().is_empty() {
                                parts.push(t.to_string());
                            }
                        }
                    }
                    Some("tool_use") => parts.push(tool_use_line(c)),
                    _ => {}
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some(("assistant", parts.join("\n")))
            }
        }
        // Tool results come back as `user` messages carrying `tool_result`
        // blocks — show the first few lines under the call that produced them,
        // flagged as an error on refusal/failure. (#35)
        "user" => {
            let content = v.get("message")?.get("content")?.as_array()?;
            let mut parts = Vec::new();
            let mut any_error = false;
            for c in content {
                if c.get("type").and_then(Value::as_str) == Some("tool_result") {
                    if let Some((text, is_error)) = tool_result_lines(c) {
                        any_error |= is_error;
                        parts.push(text);
                    }
                }
            }
            if parts.is_empty() {
                None
            } else {
                Some((if any_error { "error" } else { "result" }, parts.join("\n")))
            }
        }
        "result" => {
            let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let text = v
                .get("result")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some((if is_error { "error" } else { "result" }, text))
        }
        _ => None,
    }
}

/// Truncate to `n` characters (by char, not byte), adding an ellipsis. (#35)
fn truncate(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() > n {
        let head: String = s.chars().take(n).collect();
        format!("{head}…")
    } else {
        s.to_string()
    }
}

/// One compact line describing a `tool_use` block and its main input. (#35)
fn tool_use_line(c: &Value) -> String {
    let name = c.get("name").and_then(Value::as_str).unwrap_or("tool");
    // `mcp__<server>__<tool>` → "mcp <tool>" for readability.
    let label = match name.strip_prefix("mcp__") {
        Some(rest) => format!("mcp {}", rest.rsplit("__").next().unwrap_or(rest)),
        None => name.to_string(),
    };
    match tool_detail(name, c.get("input")) {
        Some(d) if !d.is_empty() => format!("⚙ {label}: {d}"),
        _ => format!("⚙ {label}"),
    }
}

/// The salient input for a tool call — command, path, pattern, etc. (#35)
fn tool_detail(name: &str, input: Option<&Value>) -> Option<String> {
    let input = input?;
    let s = |k: &str| input.get(k).and_then(Value::as_str);
    let d = match name {
        "Bash" => truncate(s("command")?.lines().next().unwrap_or(""), 160),
        "Edit" | "Write" | "Read" | "NotebookEdit" => s("file_path")?.to_string(),
        "Grep" => match s("path") {
            Some(p) => format!("\"{}\" in {p}", s("pattern")?),
            None => format!("\"{}\"", s("pattern")?),
        },
        "Glob" => s("pattern")?.to_string(),
        "WebFetch" => s("url")?.to_string(),
        "WebSearch" => s("query")?.to_string(),
        "Task" => s("description").unwrap_or("").to_string(),
        "TodoWrite" => {
            let n = input
                .get("todos")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            format!("{n} todos")
        }
        _ => truncate(&compact_args(input), 160),
    };
    Some(d)
}

/// `{k: v, …}` rendering of an input object, for unknown / MCP tools. (#35)
fn compact_args(input: &Value) -> String {
    match input.as_object() {
        Some(map) if !map.is_empty() => {
            let parts: Vec<String> = map
                .iter()
                .take(4)
                .map(|(k, v)| {
                    let vs = match v {
                        Value::String(s) => truncate(s, 40),
                        other => truncate(&other.to_string(), 40),
                    };
                    format!("{k}: {vs}")
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        _ => String::new(),
    }
}

const RESULT_MAX_LINES: usize = 5;
const RESULT_LINE_CAP: usize = 200;

/// Render a `tool_result` block as a few indented lines; `(text, is_error)`. (#35)
fn tool_result_lines(c: &Value) -> Option<(String, bool)> {
    let is_error = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    let raw = match c.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|b| {
                (b.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| b.get("text").and_then(Value::as_str))
                    .flatten()
                    .map(str::to_string)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Some(("↳ (no output)".to_string(), is_error));
    }
    let total = raw.lines().count();
    let mut lines: Vec<String> = raw
        .lines()
        .take(RESULT_MAX_LINES)
        .map(|l| format!("↳ {}", truncate(l, RESULT_LINE_CAP)))
        .collect();
    if total > RESULT_MAX_LINES {
        lines.push(format!("↳ … +{} more lines", total - RESULT_MAX_LINES));
    }
    Some((lines.join("\n"), is_error))
}

/// Extract a live partial delta (streamed token text or reasoning) from a
/// `stream_event`, for real-time display.
pub(crate) fn stream_delta(v: &Value) -> Option<(&'static str, String)> {
    if v.get("type")?.as_str()? != "stream_event" {
        return None;
    }
    let ev = v.get("event")?;
    if ev.get("type")?.as_str()? != "content_block_delta" {
        return None;
    }
    let d = ev.get("delta")?;
    match d.get("type")?.as_str()? {
        "text_delta" => Some(("text", d.get("text")?.as_str()?.to_string())),
        "thinking_delta" => Some(("thinking", d.get("thinking")?.as_str()?.to_string())),
        _ => None,
    }
}

/// Summarize the `system/init` event's MCP server statuses for the step log. (#28)
fn mcp_init_summary(v: &Value) -> Option<String> {
    if v.get("type")?.as_str()? != "system" {
        return None;
    }
    if v.get("subtype").and_then(Value::as_str) != Some("init") {
        return None;
    }
    let servers = v.get("mcp_servers")?.as_array()?;
    if servers.is_empty() {
        return Some("MCP: none (strict)".into());
    }
    let status_of = |s: &Value| s.get("status").and_then(Value::as_str).unwrap_or("?").to_string();
    if servers.len() <= 6 {
        let parts: Vec<String> = servers
            .iter()
            .filter_map(|s| Some(format!("{} {}", s.get("name")?.as_str()?, status_of(s))))
            .collect();
        Some(format!("MCP: {}", parts.join(", ")))
    } else {
        let total = servers.len();
        let connected = servers.iter().filter(|s| status_of(s) == "connected").count();
        let failed = servers.iter().filter(|s| status_of(s) == "failed").count();
        Some(format!("MCP: {total} servers — {connected} connected, {failed} failed"))
    }
}

/// Given the `system/init` event, return the first `mcp_required` server that is
/// missing or in a dead status (`failed`/`needs-auth`), if any. `pending` and
/// `connected` pass (stdio servers start async). (#28)
fn mcp_required_unmet(v: &Value, required: &[String]) -> Option<String> {
    if v.get("type")?.as_str()? != "system" {
        return None;
    }
    if v.get("subtype").and_then(Value::as_str) != Some("init") {
        return None;
    }
    let servers = v.get("mcp_servers")?.as_array()?;
    let status = |name: &str| {
        servers
            .iter()
            .find(|s| s.get("name").and_then(Value::as_str) == Some(name))
            .and_then(|s| s.get("status").and_then(Value::as_str))
    };
    for r in required {
        match status(r) {
            None => return Some(format!("{r} (not loaded)")),
            Some(st) if st == "failed" || st == "needs-auth" => return Some(format!("{r} ({st})")),
            _ => {}
        }
    }
    None
}

/// Build a filtered MCP config for a role that declares `mcp:`. Resolves server
/// definitions from the user's `~/.claude.json` and the worktree's `.mcp.json`,
/// keeps only the named ones, and writes `{"mcpServers": {...}}` to the app's
/// private data dir (never the worktree — an agent could read/commit it). Returns
/// the path to delete after the step. Best-effort. (#28)
fn write_mcp_config(app: &AppHandle, worktree: &Path, names: &[String]) -> Option<std::path::PathBuf> {
    let avail = available_mcp_servers(Some(worktree));
    let mut picked = serde_json::Map::new();
    for n in names {
        if let Some(def) = avail.get(n) {
            picked.insert(n.clone(), def.clone());
        }
    }
    let content = serde_json::json!({ "mcpServers": picked });

    let dir = app.path().app_data_dir().ok()?.join("mcp");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{}.json", uuid::Uuid::new_v4()));
    std::fs::write(&path, serde_json::to_vec(&content).ok()?).ok()?;
    Some(path)
}

/// All MCP server definitions resolvable for a run, keyed by name. Reads the
/// user's `~/.claude.json` — both the top-level `mcpServers` and every
/// `projects.<path>.mcpServers` (where Claude Code actually stores most) — plus
/// the worktree's `.mcp.json` (which overrides on a name collision). (#28)
pub(crate) fn available_mcp_servers(worktree: Option<&Path>) -> serde_json::Map<String, Value> {
    let servers_of = |v: &Value| -> Option<serde_json::Map<String, Value>> {
        v.get("mcpServers").and_then(|m| m.as_object()).cloned()
    };
    let mut avail = serde_json::Map::new();
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
        if let Some(j) = std::fs::read_to_string(Path::new(&home).join(".claude.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        {
            if let Some(m) = servers_of(&j) {
                avail.extend(m);
            }
            if let Some(projs) = j.get("projects").and_then(|p| p.as_object()) {
                for p in projs.values() {
                    if let Some(m) = servers_of(p) {
                        avail.extend(m);
                    }
                }
            }
        }
    }
    if let Some(wt) = worktree {
        if let Some(m) = std::fs::read_to_string(wt.join(".mcp.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|j| servers_of(&j))
        {
            avail.extend(m);
        }
    }
    avail
}

/// `true` if this event is the terminal `result` and reports an error.
fn result_is_error(v: &Value) -> Option<bool> {
    if v.get("type").and_then(Value::as_str) == Some("result") {
        Some(v.get("is_error").and_then(Value::as_bool).unwrap_or(false))
    } else {
        None
    }
}

#[tauri::command]
pub fn check_claude() -> ClaudeStatus {
    match std::process::Command::new("claude").arg("--version").output() {
        Ok(o) if o.status.success() => ClaudeStatus {
            installed: true,
            version: Some(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        },
        _ => ClaudeStatus {
            installed: false,
            version: None,
        },
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn run_agent(
    app: &AppHandle,
    run_session_id: &str,
    step_run_id: &str,
    step: &AgentStep,
    role: &AgentRole,
    default_cwd: &Path,
    default_model: Option<&str>,
    log_path: &Path,
    run: &AgentRun<'_>,
    knowledge: Option<&str>,
    extra_env: &[(String, String)],
    cancel: &AtomicBool,
) -> std::io::Result<AgentOutcome> {
    let claude_session = run.claude_session.to_string();
    // Combine the role's system prompt with any injected project knowledge.
    let system_prompt = match (role.system_prompt.as_deref(), knowledge) {
        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => Some(format!("{a}\n\n{b}")),
        (Some(a), _) if !a.is_empty() => Some(a.to_string()),
        (_, Some(b)) if !b.is_empty() => Some(b.to_string()),
        _ => None,
    };
    let cwd = match &step.cwd {
        Some(c) if !c.trim().is_empty() => std::path::PathBuf::from(c),
        _ => default_cwd.to_path_buf(),
    };
    // (#28) If the role declares `mcp:`, start only those servers (strict).
    let mcp_cfg = role.mcp.as_ref().and_then(|names| write_mcp_config(app, &cwd, names));
    let args = build_args(
        step,
        role,
        &claude_session,
        run.resume,
        default_model,
        system_prompt.as_deref(),
        mcp_cfg.as_deref(),
    );

    let mut child = {
        let mut c = TokioCommand::new("claude");
        c.args(&args).current_dir(&cwd);
        c.env_remove("ANTHROPIC_API_KEY"); // force subscription/OAuth billing
        c.envs(extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str()))); // (#31) LOOP_* identity
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // (#25) No console window per agent step on Windows.
        #[cfg(windows)]
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c.spawn()?
    };

    // Feed the prompt via stdin, then EOF so claude starts.
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(run.prompt.as_bytes()).await?;
        drop(stdin);
    }

    if let Some(parent) = log_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut log_file = tokio::fs::File::create(log_path).await?;

    let emit_line = |stream: &'static str, line: &str| {
        let _ = app.emit(
            "run:log",
            LogEvent {
                session_id: run_session_id.to_string(),
                step_run_id: step_run_id.to_string(),
                stream,
                line: line.to_string(),
            },
        );
    };

    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
    let (mut out_done, mut err_done) = (false, false);
    let mut is_error = false;
    let mut required_unmet = false;
    let mut cost_usd = 0.0;
    let mut tokens = 0u64;

    while !(out_done && err_done) {
        tokio::select! {
            // (H5) Poll the cancel flag so Stop interrupts a long agent turn
            // mid-stream, not only between steps.
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.start_kill();
                    emit_line("stderr", "[stopped]");
                    break;
                }
                continue;
            }
            r = out.next_line(), if !out_done => match r? {
                Some(line) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let Some((sk, d)) = stream_delta(&v) {
                            let _ = app.emit(
                                "run:stream",
                                StreamDelta {
                                    session_id: run_session_id.to_string(),
                                    step_run_id: step_run_id.to_string(),
                                    kind: sk,
                                    delta: d,
                                },
                            );
                        }
                        if let Some(summary) = mcp_init_summary(&v) {
                            let line = format!("[mcp] {summary}");
                            let _ = log_file.write_all(line.as_bytes()).await;
                            let _ = log_file.write_all(b"\n").await;
                            emit_line("agent", &line);
                            // (#28) Abort the step at startup if a required server is unavailable.
                            if let Some(req) = role.mcp_required.as_ref() {
                                if let Some(bad) = mcp_required_unmet(&v, req) {
                                    let line = format!("[mcp] required server not available: {bad} — aborting step");
                                    let _ = log_file.write_all(line.as_bytes()).await;
                                    let _ = log_file.write_all(b"\n").await;
                                    emit_line("stderr", &line);
                                    required_unmet = true;
                                    let _ = child.start_kill();
                                }
                            }
                        }
                        if let Some(err_flag) = result_is_error(&v) {
                            is_error = err_flag;
                            cost_usd = v.get("total_cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
                            if let Some(u) = v.get("usage") {
                                // Count every token class the CLI reports, not just
                                // input+output — cache read/creation dominate on a
                                // resumed thread, so a token_budget was a big
                                // underestimate without them. (arch-M1)
                                let c = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                                tokens = c("input_tokens")
                                    + c("output_tokens")
                                    + c("cache_creation_input_tokens")
                                    + c("cache_read_input_tokens");
                            }
                        }
                        if let Some((kind, text)) = humanize(&v) {
                            let rendered = format!("[{kind}] {text}");
                            let _ = log_file.write_all(rendered.as_bytes()).await;
                            let _ = log_file.write_all(b"\n").await;
                            emit_line("agent", &rendered);
                        }
                    } else {
                        // Non-JSON line (rare) — pass through verbatim.
                        let _ = log_file.write_all(line.as_bytes()).await;
                        let _ = log_file.write_all(b"\n").await;
                        emit_line("agent", &line);
                    }
                }
                None => out_done = true,
            },
            r = err.next_line(), if !err_done => match r? {
                Some(line) => {
                    let _ = log_file.write_all(b"! ").await;
                    let _ = log_file.write_all(line.as_bytes()).await;
                    let _ = log_file.write_all(b"\n").await;
                    emit_line("stderr", &line);
                }
                None => err_done = true,
            },
        }
    }

    let status = child.wait().await?;
    let _ = log_file.flush().await;
    // (#28) The filtered config may hold tokens — remove it once the step is done.
    if let Some(p) = &mcp_cfg {
        let _ = std::fs::remove_file(p);
    }
    let exit_code = status.code();
    let passed = exit_code == Some(0) && !is_error && !required_unmet;

    Ok(AgentOutcome {
        passed,
        session_id: claude_session,
        exit_code,
        cost_usd,
        tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PermissionMode;

    fn role() -> AgentRole {
        AgentRole {
            id: "r1".into(),
            name: "coder".into(),
            system_prompt: Some("be terse".into()),
            model: Some("sonnet".into()),
            effort: None,
            allowed_tools: vec!["Bash".into(), "Edit".into()],
            disallowed_tools: vec![],
            permission_mode: Some(PermissionMode::AcceptEdits),
            mcp: None,
            mcp_required: None,
        }
    }

    fn step() -> AgentStep {
        AgentStep {
            role_id: "r1".into(),
            prompt: "do the thing".into(),
            cwd: None,
            add_dirs: vec!["/extra".into()],
        }
    }

    #[test]
    fn args_include_core_flags() {
        let args = build_args(&step(), &role(), "sess-123", false, Some("opus"), Some("be terse"), None);
        let joined = args.join(" ");
        assert!(joined.contains("-p"));
        assert!(joined.contains("--output-format stream-json"));
        assert!(joined.contains("--session-id sess-123"));
        assert!(joined.contains("--permission-mode acceptEdits"));
        // Role model wins over default.
        assert!(joined.contains("--model sonnet"));
        assert!(joined.contains("--allowedTools Bash,Edit"));
        assert!(joined.contains("--append-system-prompt"));
        assert!(joined.contains("--add-dir /extra"));
        // No MCP flags unless a config is supplied.
        assert!(!joined.contains("--strict-mcp-config"));
        // The prompt must NOT be an argv entry (it goes via stdin).
        assert!(!args.iter().any(|a| a == "do the thing"));
    }

    #[test]
    fn mcp_config_adds_strict_flags() {
        let p = std::path::Path::new("/tmp/mcp.json");
        let args = build_args(&step(), &role(), "s", false, None, None, Some(p));
        let joined = args.join(" ");
        assert!(joined.contains("--mcp-config /tmp/mcp.json"));
        assert!(joined.contains("--strict-mcp-config"));
    }

    #[test]
    fn resume_uses_resume_flag() {
        let create = build_args(&step(), &role(), "s1", false, None, None, None);
        assert!(create.iter().any(|a| a == "--session-id"));
        assert!(!create.iter().any(|a| a == "--resume"));

        let resume = build_args(&step(), &role(), "s1", true, None, None, None);
        assert!(resume.iter().any(|a| a == "--resume"));
        assert!(!resume.iter().any(|a| a == "--session-id"));
    }

    #[test]
    fn default_model_used_when_role_has_none() {
        let mut r = role();
        r.model = None;
        let args = build_args(&step(), &r, "s", false, Some("haiku"), None, None);
        assert!(args.join(" ").contains("--model haiku"));
    }

    #[test]
    fn humanize_assistant_and_result() {
        let assistant = serde_json::json!({
            "type": "assistant",
            "message": { "content": [
                { "type": "text", "text": "hello" },
                { "type": "tool_use", "name": "Edit", "input": { "file_path": "src/a.rs" } },
                { "type": "tool_use", "name": "Bash", "input": { "command": "npm test\n--x" } }
            ] }
        });
        let (k, t) = humanize(&assistant).unwrap();
        assert_eq!(k, "assistant");
        assert!(t.contains("hello"));
        assert!(t.contains("⚙ Edit: src/a.rs"), "got: {t}");
        assert!(t.contains("⚙ Bash: npm test"), "got: {t}");

        // mcp__ tools lose their server prefix.
        let mcp = serde_json::json!({
            "type": "assistant",
            "message": { "content": [
                { "type": "tool_use", "name": "mcp__loop__sessions_list", "input": { "status": "running" } }
            ] }
        });
        assert!(humanize(&mcp).unwrap().1.starts_with("⚙ mcp sessions_list:"));

        // tool_result arrives as a `user` message; errors are flagged, output trimmed to a few lines.
        let ok_res = serde_json::json!({
            "type": "user",
            "message": { "content": [
                { "type": "tool_result", "content": "2 passed\n1 failed\na\nb\nc\nd\ne", "is_error": false }
            ] }
        });
        let (k, t) = humanize(&ok_res).unwrap();
        assert_eq!(k, "result");
        assert!(t.contains("↳ 2 passed") && t.contains("+2 more lines"), "got: {t}");

        let err_res = serde_json::json!({
            "type": "user",
            "message": { "content": [
                { "type": "tool_result", "content": [{ "type": "text", "text": "permission denied" }], "is_error": true }
            ] }
        });
        assert_eq!(humanize(&err_res).unwrap().0, "error");

        let ok = serde_json::json!({ "type": "result", "is_error": false, "result": "done" });
        assert_eq!(humanize(&ok).unwrap().0, "result");
        assert_eq!(result_is_error(&ok), Some(false));

        let bad = serde_json::json!({ "type": "result", "is_error": true, "result": "nope" });
        assert_eq!(humanize(&bad).unwrap().0, "error");
        assert_eq!(result_is_error(&bad), Some(true));

        // Partial/init events are not surfaced.
        assert!(humanize(&serde_json::json!({ "type": "system" })).is_none());
    }
}
