//! Interactive, multi-turn chat sessions (Claude Code style).
//!
//! A chat session owns a persistent `claude` session id. Each user message runs
//! one `claude -p` turn: the first with `--session-id`, later ones with
//! `--resume`, so the agent keeps full context. Turns stream structured
//! `chat:event` messages to the UI and persist the transcript to `chat_messages`.
//! Billing is the user's subscription (ANTHROPIC_API_KEY is stripped).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;
use uuid::Uuid;

use crate::db::Db;

/// Per-chat cancellation flags so a running turn can be interrupted. (#4)
#[derive(Default)]
pub struct ChatCancels(pub Mutex<HashMap<String, Arc<AtomicBool>>>);

/// Interrupt a chat session's in-flight turn.
#[tauri::command]
pub fn stop_chat(app: AppHandle, session_id: String) -> Result<(), String> {
    let reg = app.state::<ChatCancels>();
    let map = reg.0.lock().map_err(|e| e.to_string())?;
    if let Some(flag) = map.get(&session_id) {
        flag.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Stored per-session config (also serves as the session's snapshot JSON; the
/// `name` field doubles as the session title for the sessions list).
#[derive(Serialize, Deserialize, Clone)]
pub struct ChatConfig {
    pub name: String,
    /// The main repo/checkout folder the user points at. A worktree is derived
    /// from it automatically (Claude Code style).
    #[serde(default)]
    pub checkout_dir: Option<String>,
    /// Actual working directory the agent runs in (the derived worktree, or the
    /// checkout folder if it isn't a git repo). Set by the backend on create.
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default = "default_true")]
    pub worktree: bool,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_permission")]
    pub permission_mode: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
}

fn default_permission() -> String {
    "acceptEdits".to_string()
}
fn default_true() -> bool {
    true
}

#[derive(Serialize)]
pub struct ChatMessage {
    pub id: String,
    pub role: String,
    pub content: String,
    pub meta_json: Option<String>,
    pub created_at: String,
}

#[derive(Serialize)]
pub struct ChatDetail {
    pub id: String,
    pub status: String,
    pub config: ChatConfig,
    pub agent_session_id: Option<String>,
    pub branch: Option<String>,
    pub messages: Vec<ChatMessage>,
}

#[derive(Clone, Serialize)]
struct ChatEvent {
    session_id: String,
    role: &'static str, // assistant | tool | result | error
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
}

#[derive(Clone, Serialize)]
struct ChatStatusEvent {
    session_id: String,
    status: String,
}

#[derive(Clone, Serialize)]
struct ChatStream {
    session_id: String,
    kind: &'static str, // "text" | "thinking"
    delta: String,
}

fn insert_message(
    conn: &Connection,
    session_id: &str,
    role: &str,
    content: &str,
    meta: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO chat_messages (id, session_id, role, content, meta_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Uuid::new_v4().to_string(),
            session_id,
            role,
            content,
            meta,
            Utc::now().to_rfc3339()
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn with_conn<R>(
    app: &AppHandle,
    f: impl FnOnce(&Connection) -> Result<R, String>,
) -> Result<R, String> {
    let st = app.state::<Db>();
    let conn = st.inner().0.lock().map_err(|e| e.to_string())?;
    f(&conn)
}

/// Create a new chat session (status `idle`) and return its id.
#[tauri::command]
pub fn create_chat_session(app: AppHandle, config: ChatConfig) -> Result<String, String> {
    let session_id = Uuid::new_v4().to_string();
    let agent_session_id = Uuid::new_v4().to_string();

    // The checkout folder defaults to the repo configured once in Settings.
    let mut config = config;
    let configured = with_conn(&app, |c| Ok(crate::settings::get(c, crate::settings::REPO_PATH)))?;
    let checkout = config
        .checkout_dir
        .clone()
        .filter(|d| !d.trim().is_empty())
        .or(configured);
    if checkout.is_none() {
        return Err("Set your project repository in Settings first.".into());
    }
    config.checkout_dir = checkout;

    // Derive the working directory: auto-create a worktree off the checkout
    // folder when it's a git repo, so each session is isolated.
    let mut working_dir = config.checkout_dir.clone();
    if config.worktree {
        if let Some(dir) = config.checkout_dir.as_deref().filter(|d| !d.trim().is_empty()) {
            let base = PathBuf::from(dir);
            if crate::git::is_repo(&base) {
                let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
                let wt = app_data.join("worktrees").join(&session_id);
                let _ = std::fs::create_dir_all(wt.parent().unwrap());
                let branch = format!("loop/{}", &session_id[..8]);
                match crate::git::create_worktree(&base, &wt, &branch, "HEAD") {
                    Ok(()) => working_dir = Some(wt.to_string_lossy().into_owned()),
                    Err(e) => eprintln!("worktree unavailable, using checkout dir: {e}"),
                }
            }
        }
    }
    config.working_dir = working_dir;

    let snapshot = serde_json::to_string(&config).map_err(|e| e.to_string())?;
    let now = Utc::now().to_rfc3339();
    with_conn(&app, |c| {
        c.execute(
            "INSERT INTO sessions
                (id, pipeline_id, pipeline_snapshot_json, status, kind, working_dir, agent_session_id, started_at)
             VALUES (?1, NULL, ?2, 'idle', 'chat', ?3, ?4, ?5)",
            params![session_id, snapshot, config.working_dir, agent_session_id, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(session_id)
}

#[tauri::command]
pub fn get_chat(app: AppHandle, session_id: String) -> Result<ChatDetail, String> {
    with_conn(&app, |c| {
        let (snapshot, status, agent_session_id): (String, String, Option<String>) = c
            .query_row(
                "SELECT pipeline_snapshot_json, status, agent_session_id FROM sessions WHERE id = ?1 AND kind = 'chat'",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("Chat '{session_id}' not found"),
                other => other.to_string(),
            })?;
        let config: ChatConfig = serde_json::from_str(&snapshot).map_err(|e| e.to_string())?;

        let mut stmt = c
            .prepare(
                "SELECT id, role, content, meta_json, created_at FROM chat_messages
                 WHERE session_id = ?1 ORDER BY created_at ASC, rowid ASC",
            )
            .map_err(|e| e.to_string())?;
        let messages = stmt
            .query_map(params![session_id], |r| {
                Ok(ChatMessage {
                    id: r.get(0)?,
                    role: r.get(1)?,
                    content: r.get(2)?,
                    meta_json: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        // Derive from the worktree folder name rather than spawning `git` per
        // open (costly on Windows). Our worktree dirs are uuids → loop/<first 8>.
        let branch = config.working_dir.as_deref().and_then(|d| {
            let base = std::path::Path::new(d).file_name()?.to_str()?;
            (base.len() >= 32).then(|| format!("loop/{}", &base[..8]))
        });
        Ok(ChatDetail {
            id: session_id.clone(),
            status,
            config,
            agent_session_id,
            branch,
            messages,
        })
    })
}

fn load_messages(c: &rusqlite::Connection, session_id: &str) -> Result<Vec<ChatMessage>, String> {
    let mut stmt = c
        .prepare(
            "SELECT id, role, content, meta_json, created_at FROM chat_messages
             WHERE session_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )
        .map_err(|e| e.to_string())?;
    stmt.query_map(params![session_id], |r| {
        Ok(ChatMessage {
            id: r.get(0)?,
            role: r.get(1)?,
            content: r.get(2)?,
            meta_json: r.get(3)?,
            created_at: r.get(4)?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<Vec<_>, _>>()
    .map_err(|e| e.to_string())
}

/// Messages of any session (used by the checkpoint chat, which hangs off a
/// pipeline session, not a `chat` one).
#[tauri::command]
pub fn list_chat_messages(app: AppHandle, session_id: String) -> Result<Vec<ChatMessage>, String> {
    with_conn(&app, |c| load_messages(c, &session_id))
}

/// Talk to a loop session's paused agent at a `wait` checkpoint: resume its
/// claude session in the worktree (edits allowed) and stream the reply. Unlike
/// a chat session, this must NOT change the session status — it stays `waiting`
/// so the checkpoint banner remains until the dev approves. (checkpoint chat)
#[tauri::command]
pub fn send_checkpoint_message(app: AppHandle, session_id: String, message: String) -> Result<(), String> {
    let (config, agent_session_id, resume): (ChatConfig, String, bool) = with_conn(&app, |c| {
        let (snapshot, working_dir, agent_sid): (String, Option<String>, Option<String>) = c
            .query_row(
                "SELECT pipeline_snapshot_json, working_dir, agent_session_id FROM sessions WHERE id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => format!("Session '{session_id}' not found"),
                other => other.to_string(),
            })?;
        // The pipeline's default model, if any (snapshot is a PipelineDefinition).
        let model = serde_json::from_str::<Value>(&snapshot)
            .ok()
            .and_then(|v| v.get("default_model").and_then(Value::as_str).map(str::to_string));
        let config = ChatConfig {
            name: "checkpoint".into(),
            checkout_dir: None,
            working_dir,
            worktree: false,
            model,
            permission_mode: "acceptEdits".into(),
            system_prompt: None,
            allowed_tools: vec![],
        };
        // The phase agent already ran → resume its claude session to keep full
        // context. If unset (a checkpoint before any agent), start a fresh id.
        match agent_sid {
            Some(sid) => Ok((config, sid, true)),
            None => {
                let fresh = Uuid::new_v4().to_string();
                crate::session::set_agent_session_id(c, &session_id, &fresh)?;
                Ok((config, fresh, false))
            }
        }
    })?;

    with_conn(&app, |c| insert_message(c, &session_id, "user", &message, None))?;
    let _ = app.emit(
        "chat:event",
        ChatEvent { session_id: session_id.clone(), role: "assistant", text: String::new(), tool: None },
    );

    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut m) = app.state::<ChatCancels>().0.lock() {
        m.insert(session_id.clone(), cancel.clone());
    }

    // (arch-H1) Own the agent thread for the whole turn, so the loop can't resume
    // the same claude session concurrently if the dev clicks Approve mid-reply.
    let agent_lock = crate::run::agent_lock(&app, &session_id);
    tauri::async_runtime::spawn(async move {
        let _owned = agent_lock.lock().await;
        let _ = app.emit(
            "chat:status",
            ChatStatusEvent { session_id: session_id.clone(), status: "running".into() },
        );
        if let Err(e) = run_turn(&app, &session_id, &config, &agent_session_id, resume, &message, &cancel).await {
            let _ = with_conn(&app, |c| insert_message(c, &session_id, "error", &e, None));
            let _ = app.emit(
                "chat:event",
                ChatEvent { session_id: session_id.clone(), role: "error", text: e, tool: None },
            );
        }
        if let Ok(mut m) = app.state::<ChatCancels>().0.lock() {
            m.remove(&session_id);
        }
        // (#1) The agent may have edited files in the worktree this turn — refresh
        // the session diff so the detail's Changes tab reflects it.
        crate::run::recapture_diff(&app, &session_id);
        // Status intentionally left as `waiting` — see the doc comment above.
        let _ = app.emit(
            "chat:status",
            ChatStatusEvent { session_id: session_id.clone(), status: "idle".into() },
        );
    });
    Ok(())
}

/// Build the claude argument vector for one chat turn.
fn build_turn_args(config: &ChatConfig, agent_session_id: &str, resume: bool) -> Vec<String> {
    let (flag, val) = if resume {
        ("--resume", agent_session_id)
    } else {
        ("--session-id", agent_session_id)
    };
    let mut args = vec![
        "-p".into(),
        "--output-format".into(),
        "stream-json".into(),
        "--include-partial-messages".into(),
        "--verbose".into(),
        flag.into(),
        val.to_string(),
        "--permission-mode".into(),
        config.permission_mode.clone(),
    ];
    if let Some(m) = config.model.as_deref().filter(|m| !m.is_empty()) {
        args.push("--model".into());
        args.push(m.to_string());
    }
    if let Some(sp) = config.system_prompt.as_deref().filter(|s| !s.is_empty()) {
        args.push("--append-system-prompt".into());
        args.push(sp.to_string());
    }
    if !config.allowed_tools.is_empty() {
        args.push("--allowedTools".into());
        args.push(config.allowed_tools.join(","));
    }
    args
}

/// Turn a stream-json assistant/result event into chat events to emit + persist.
fn events_from(v: &Value) -> Vec<(&'static str, String, Option<String>)> {
    let mut out = Vec::new();
    match v.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            if let Some(content) = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) {
                for c in content {
                    match c.get("type").and_then(Value::as_str) {
                        Some("text") => {
                            if let Some(t) = c.get("text").and_then(Value::as_str) {
                                if !t.trim().is_empty() {
                                    out.push(("assistant", t.to_string(), None));
                                }
                            }
                        }
                        Some("tool_use") => {
                            let name = c.get("name").and_then(Value::as_str).unwrap_or("tool").to_string();
                            let summary = c
                                .get("input")
                                .map(summarize_tool_input)
                                .unwrap_or_default();
                            out.push(("tool", summary, Some(name)));
                        }
                        _ => {}
                    }
                }
            }
        }
        Some("result") => {
            let is_err = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let text = v.get("result").and_then(Value::as_str).unwrap_or("").to_string();
            out.push((if is_err { "error" } else { "result" }, text, None));
        }
        _ => {}
    }
    out
}

fn summarize_tool_input(input: &Value) -> String {
    // Prefer a file path / command / pattern if present; else compact JSON.
    for key in ["file_path", "path", "command", "pattern", "url"] {
        if let Some(s) = input.get(key).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    let s = input.to_string();
    // Truncate by char, not byte — `&s[..160]` panics on a multibyte boundary
    // (non-ASCII tool input). (review L8)
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

/// Send a user message; runs one turn in the background, streaming events.
#[tauri::command]
pub fn send_chat_message(app: AppHandle, session_id: String, message: String) -> Result<(), String> {
    // Load config + agent session id + whether this is the first turn.
    let (config, agent_session_id, resume): (ChatConfig, String, bool) = with_conn(&app, |c| {
        let (snapshot, agent_sid): (String, Option<String>) = c
            .query_row(
                "SELECT pipeline_snapshot_json, agent_session_id FROM sessions WHERE id = ?1 AND kind = 'chat'",
                params![session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| e.to_string())?;
        let config: ChatConfig = serde_json::from_str(&snapshot).map_err(|e| e.to_string())?;
        let prior: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE session_id = ?1 AND role IN ('assistant','result','error')",
                params![session_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let agent_sid = agent_sid.ok_or("chat session missing agent id")?;
        Ok((config, agent_sid, prior > 0))
    })?;

    // Persist + echo the user message immediately.
    with_conn(&app, |c| insert_message(c, &session_id, "user", &message, None))?;
    let _ = app.emit(
        "chat:event",
        ChatEvent { session_id: session_id.clone(), role: "assistant", text: String::new(), tool: None },
    );

    // Register a cancel flag so stop_chat can interrupt this turn. (#4)
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut m) = app.state::<ChatCancels>().0.lock() {
        m.insert(session_id.clone(), cancel.clone());
    }

    tauri::async_runtime::spawn(async move {
        let _ = app.emit(
            "chat:status",
            ChatStatusEvent { session_id: session_id.clone(), status: "running".into() },
        );
        let _ = with_conn(&app, |c| crate::session::set_status(c, &session_id, "running"));

        if let Err(e) = run_turn(&app, &session_id, &config, &agent_session_id, resume, &message, &cancel).await {
            let _ = with_conn(&app, |c| insert_message(c, &session_id, "error", &e, None));
            let _ = app.emit(
                "chat:event",
                ChatEvent { session_id: session_id.clone(), role: "error", text: e, tool: None },
            );
        }
        if let Ok(mut m) = app.state::<ChatCancels>().0.lock() {
            m.remove(&session_id);
        }

        let _ = with_conn(&app, |c| crate::session::set_status(c, &session_id, "idle"));
        let _ = app.emit(
            "chat:status",
            ChatStatusEvent { session_id: session_id.clone(), status: "idle".into() },
        );
    });
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    app: &AppHandle,
    session_id: &str,
    config: &ChatConfig,
    agent_session_id: &str,
    resume: bool,
    message: &str,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let cwd = match config.working_dir.as_deref().filter(|d| !d.trim().is_empty()) {
        Some(d) => {
            let p = PathBuf::from(d);
            if !p.is_dir() {
                return Err(format!("Project folder not found: {d}"));
            }
            p
        }
        None => std::env::current_dir().unwrap_or_default(),
    };
    let args = build_turn_args(config, agent_session_id, resume);

    let mut child = {
        let mut c = TokioCommand::new("claude");
        c.args(&args).current_dir(&cwd);
        c.env_remove("ANTHROPIC_API_KEY");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // (#25) No console window per chat turn on Windows.
        #[cfg(windows)]
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c.spawn().map_err(|e| e.to_string())?
    };
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(message.as_bytes()).await.map_err(|e| e.to_string())?;
        drop(stdin);
    }

    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
    let (mut out_done, mut err_done) = (false, false);
    let mut turn_error: Option<String> = None;
    let mut stopped = false;

    while !(out_done && err_done) {
        tokio::select! {
            // (#4) Poll for an interrupt and kill the turn promptly.
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.start_kill();
                    stopped = true;
                    break;
                }
            }
            r = out.next_line(), if !out_done => match r.map_err(|e| e.to_string())? {
                Some(line) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let Some((kind, delta)) = crate::agent::stream_delta(&v) {
                            let _ = app.emit(
                                "chat:stream",
                                ChatStream { session_id: session_id.to_string(), kind, delta },
                            );
                        }
                        for (role, text, tool) in events_from(&v) {
                            if role == "error" { turn_error = Some(text.clone()); }
                            let meta = tool.as_ref().map(|t| json!({ "tool": t }).to_string());
                            let _ = with_conn(app, |c| insert_message(c, session_id, role, &text, meta.as_deref()));
                            let _ = app.emit(
                                "chat:event",
                                ChatEvent { session_id: session_id.to_string(), role, text, tool },
                            );
                        }
                    }
                }
                None => out_done = true,
            },
            r = err.next_line(), if !err_done => match r.map_err(|e| e.to_string())? {
                Some(_line) => {} // stderr is noisy; surfaced only if the process fails
                None => err_done = true,
            },
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    if stopped {
        // Interrupted by the user — record it, don't surface as an error.
        let _ = with_conn(app, |c| insert_message(c, session_id, "result", "(stopped)", None));
        let _ = app.emit(
            "chat:event",
            ChatEvent { session_id: session_id.to_string(), role: "result", text: "(stopped)".into(), tool: None },
        );
        return Ok(());
    }
    if !status.success() && turn_error.is_none() {
        return Err(format!("claude exited with {}", status.code().unwrap_or(-1)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ChatConfig {
        ChatConfig {
            name: "Chat".into(),
            checkout_dir: None,
            working_dir: None,
            worktree: true,
            model: Some("sonnet".into()),
            permission_mode: "acceptEdits".into(),
            system_prompt: Some("be nice".into()),
            allowed_tools: vec!["Bash".into()],
        }
    }

    #[test]
    fn first_turn_uses_session_id_then_resume() {
        let create = build_turn_args(&cfg(), "sid", false);
        assert!(create.iter().any(|a| a == "--session-id"));
        assert!(!create.iter().any(|a| a == "--resume"));
        assert!(create.join(" ").contains("--model sonnet"));
        assert!(create.join(" ").contains("--allowedTools Bash"));

        let resume = build_turn_args(&cfg(), "sid", true);
        assert!(resume.iter().any(|a| a == "--resume"));
        assert!(!resume.iter().any(|a| a == "--session-id"));
    }

    #[test]
    fn parses_assistant_text_tool_and_result() {
        let v = json!({
            "type": "assistant",
            "message": { "content": [
                { "type": "text", "text": "hi" },
                { "type": "tool_use", "name": "Edit", "input": { "file_path": "a.rs" } }
            ] }
        });
        let evs = events_from(&v);
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0].0, "assistant");
        assert_eq!(evs[1].0, "tool");
        assert_eq!(evs[1].1, "a.rs");
        assert_eq!(evs[1].2.as_deref(), Some("Edit"));

        let res = events_from(&json!({ "type": "result", "is_error": false, "result": "done" }));
        assert_eq!(res[0].0, "result");
        let err = events_from(&json!({ "type": "result", "is_error": true, "result": "boom" }));
        assert_eq!(err[0].0, "error");
    }
}
