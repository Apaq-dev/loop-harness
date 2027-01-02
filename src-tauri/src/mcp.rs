//! Localhost MCP server so Claude Code (or any MCP client) can drive the app:
//! create/improve loops (recipe YAML), start sessions, and check progress.
//!
//! It's hosted *inside* the running Tauri app, so every tool reuses the same
//! internals the GUI commands use — and whatever you do from Claude Code shows
//! up live in the app's Sessions dashboard. Minimal JSON-RPC over HTTP (MCP
//! `initialize` / `tools/list` / `tools/call`), bound to 127.0.0.1 only.

use std::path::PathBuf;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::db::Db;
use crate::experts::{self, Expert};
use crate::{knowledge, pipeline, recipes, run, session, settings};

pub const DEFAULT_PORT: u16 = 4319;

#[derive(Clone)]
struct McpState {
    app: AppHandle,
}

/// Spawn the MCP HTTP server on 127.0.0.1:`port` (no-op on bind failure, logged).
pub fn start(app: AppHandle, port: u16) {
    tauri::async_runtime::spawn(async move {
        let router = Router::new()
            .route("/mcp", post(handle))
            .route("/", post(handle))
            .with_state(McpState { app });
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => {
                eprintln!("[mcp] listening on http://{addr}/mcp");
                let _ = axum::serve(l, router).await;
            }
            Err(e) => eprintln!("[mcp] could not bind {addr}: {e}"),
        }
    });
}

async fn handle(State(st): State<McpState>, Json(req): Json<Value>) -> Response {
    // Support a JSON-RPC batch (array) or a single request/notification.
    if let Some(arr) = req.as_array() {
        // An empty batch is itself an invalid request per JSON-RPC 2.0. (M1)
        if arr.is_empty() {
            return Json(json!({
                "jsonrpc": "2.0", "id": Value::Null,
                "error": { "code": -32600, "message": "invalid request: empty batch" }
            }))
            .into_response();
        }
        let mut out = Vec::new();
        for r in arr {
            if let Some(resp) = dispatch(&st, r).await {
                out.push(resp);
            }
        }
        return Json(Value::Array(out)).into_response();
    }
    match dispatch(&st, &req).await {
        Some(resp) => Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(), // notification: no body
    }
}

/// Returns `Some(response)` for a request, `None` for a notification.
async fn dispatch(st: &McpState, req: &Value) -> Option<Value> {
    let method = req.get("method")?.as_str()?;
    let id = req.get("id").cloned();
    if id.is_none() {
        return None; // notification (e.g. notifications/initialized)
    }
    let id = id.unwrap();
    // JSON-RPC error codes: -32601 method-not-found, -32602 invalid-params. Tool
    // *business* errors are returned as a normal result with `isError` (MCP
    // convention), not as a protocol error. (M1)
    let result: Result<Value, (i64, String)> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "loop-harness", "version": env!("CARGO_PKG_VERSION") }
        })),
        "tools/list" => Ok(json!({ "tools": tool_specs() })),
        "tools/call" => call_tool(st, req.get("params")).await.map_err(|e| (-32602, e)),
        "ping" => Ok(json!({})),
        other => Err((-32601, format!("method not found: '{other}'"))),
    };
    Some(match result {
        Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": v }),
        Err((code, msg)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }),
    })
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required })
}

fn tool_specs() -> Value {
    json!([
        { "name": "loops_list", "description": "List the available loops (recipe files).", "inputSchema": obj(json!({}), &[]) },
        { "name": "loops_get", "description": "Read a loop's recipe YAML.", "inputSchema": obj(json!({ "name": { "type": "string" } }), &["name"]) },
        { "name": "loops_save", "description": "Create or improve a loop: validates the recipe YAML, writes it, and imports it.", "inputSchema": obj(json!({ "name": { "type": "string" }, "yaml": { "type": "string" } }), &["name", "yaml"]) },
        { "name": "loops_delete", "description": "Delete a loop's recipe file.", "inputSchema": obj(json!({ "name": { "type": "string" } }), &["name"]) },
        { "name": "sessions_start", "description": "Start a session: run a loop on a task. Returns the session id. Pass 'vars' to bind launch placeholders (e.g. mr_iid, mr_branch, project). Pass 'repo' (label or path) when the same loop name exists in more than one repo.", "inputSchema": obj(json!({ "loop": { "type": "string" }, "task": { "type": "string" }, "repo": { "type": "string", "description": "Registered repo label or path, to disambiguate the loop." }, "vars": { "type": "object", "description": "Extra {{placeholder}} values, e.g. {\"mr_iid\":\"42\"}" } }), &["loop"]) },
        { "name": "sessions_list", "description": "List sessions (optionally filter by status).", "inputSchema": obj(json!({ "status": { "type": "string" } }), &[]) },
        { "name": "sessions_get", "description": "Get a session's progress: status, current step, blocked?, cost, and a recent log tail.", "inputSchema": obj(json!({ "id": { "type": "string" } }), &["id"]) },
        { "name": "sessions_continue", "description": "Continue a session paused at a checkpoint. 'guidance' steers later steps; set approved=false to request changes (a loop phase re-runs its agent with the guidance as feedback).", "inputSchema": obj(json!({ "id": { "type": "string" }, "guidance": { "type": "string" }, "approved": { "type": "boolean" } }), &["id"]) },
        { "name": "sessions_stop", "description": "Stop a running session.", "inputSchema": obj(json!({ "id": { "type": "string" } }), &["id"]) },
        { "name": "sessions_resume", "description": "Resume an interrupted session from where it stopped.", "inputSchema": obj(json!({ "id": { "type": "string" } }), &["id"]) },
        { "name": "sessions_rename", "description": "Set a session's title (empty reverts to the default). A recipe can also set it mid-run via .loop/title.txt.", "inputSchema": obj(json!({ "id": { "type": "string" }, "title": { "type": "string" } }), &["id"]) },
        { "name": "sessions_facts", "description": "Get a session's facts as JSON: status, cost/tokens, every step run (name, kind, round, status, exit, cost, log path), and the checkpoint history. The same contract a step reads from .loop/session.json in its worktree.", "inputSchema": obj(json!({ "id": { "type": "string" } }), &["id"]) },
        { "name": "experts_list", "description": "List the agent experts (reusable personas; a recipe role matching an expert's role id inherits its prompt + memory). Pass 'repo' (label/path) to scope to one repo.", "inputSchema": obj(json!({ "repo": { "type": "string" } }), &[]) },
        { "name": "experts_save", "description": "Create or update an expert persona. Set 'id' to the recipe role id it backs (e.g. monolith-coder) and 'repo' (label/path) to the repo it belongs to (defaults to the sole repo). Experts are scoped per repo.", "inputSchema": obj(json!({ "id": { "type": "string", "description": "the recipe role id this expert backs" }, "repo": { "type": "string" }, "name": { "type": "string" }, "system_prompt": { "type": "string" }, "model": { "type": "string" }, "permission": { "type": "string", "description": "default|acceptEdits|plan|bypassPermissions" }, "domain": { "type": "string" }, "mcp": { "type": "array", "description": "Default MCP server names a matching role inherits when it omits mcp:" } }), &["name"]) },
        { "name": "experts_delete", "description": "Delete an expert. Pass its role id (+ 'repo' to disambiguate) or its surrogate id from experts_list.", "inputSchema": obj(json!({ "id": { "type": "string" }, "repo": { "type": "string" } }), &["id"]) },
        { "name": "knowledge_add", "description": "Add a memory/knowledge entry. Set 'expert' (a role id) + 'repo' to attach it to that expert's memory, or 'project' (defaults to 'default', which is the repo path for a run). Create the expert first with experts_save.", "inputSchema": obj(json!({ "expert": { "type": "string", "description": "a role id; attach this memory to that expert" }, "repo": { "type": "string" }, "project": { "type": "string" }, "kind": { "type": "string", "description": "convention|fix|pitfall|pref" }, "title": { "type": "string" }, "body": { "type": "string" }, "tags": { "type": "string" }, "weight": { "type": "number", "description": "Relevance multiplier (default 1.0); raise for must-always-apply rules." } }), &["title", "body"]) },
        { "name": "knowledge_list", "description": "List memory/knowledge entries for an 'expert' (role id, + 'repo') or a 'project'.", "inputSchema": obj(json!({ "expert": { "type": "string" }, "repo": { "type": "string" }, "project": { "type": "string" } }), &[]) },
        { "name": "mcp_servers_list", "description": "List MCP server names available to recipes (from your Claude config). Use these exact names in a role's mcp: field.", "inputSchema": obj(json!({}), &[]) },
    ])
}

async fn call_tool(st: &McpState, params: Option<&Value>) -> Result<Value, String> {
    let params = params.ok_or("missing params")?;
    let name = params.get("name").and_then(Value::as_str).ok_or("missing tool name")?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);

    let text: Result<String, String> = match name {
        "loops_list" => loops_list(st),
        "loops_get" => loops_get(st, &s("name").ok_or("name required")?),
        "loops_save" => loops_save(st, &s("name").ok_or("name required")?, &s("yaml").ok_or("yaml required")?),
        "loops_delete" => loops_delete(st, &s("name").ok_or("name required")?),
        "sessions_start" => {
            let vars = args
                .get("vars")
                .and_then(Value::as_object)
                .map(|o| {
                    // Coerce scalars to string so e.g. {"mr_iid": 42} binds rather
                    // than silently dropping (it fed the MR gate a missing var). (M2)
                    o.iter()
                        .filter_map(|(k, v)| {
                            match v {
                                Value::String(s) => Some(s.clone()),
                                Value::Number(n) => Some(n.to_string()),
                                Value::Bool(b) => Some(b.to_string()),
                                _ => None,
                            }
                            .map(|s| (k.clone(), s))
                        })
                        .collect::<std::collections::BTreeMap<String, String>>()
                })
                .unwrap_or_default();
            sessions_start(st, &s("loop").ok_or("loop required")?, s("task"), vars, s("repo")).await
        }
        "sessions_list" => sessions_list(st, s("status")),
        "sessions_get" => sessions_get(st, &s("id").ok_or("id required")?),
        "sessions_continue" => {
            let approved = args.get("approved").and_then(Value::as_bool);
            run::continue_session(st.app.clone(), s("id").ok_or("id required")?, s("guidance"), approved)?;
            Ok("Continued.".into())
        }
        "sessions_stop" => {
            run::stop_session(st.app.clone(), s("id").ok_or("id required")?)?;
            Ok("Stopping.".into())
        }
        "sessions_resume" => {
            run::resume_session(st.app.clone(), s("id").ok_or("id required")?)?;
            Ok("Resuming.".into())
        }
        "sessions_rename" => {
            session::rename_session(st.app.state::<Db>(), s("id").ok_or("id required")?, s("title").unwrap_or_default())?;
            Ok("Renamed.".into())
        }
        "sessions_facts" => {
            let id = s("id").ok_or("id required")?;
            let db = st.app.state::<Db>();
            let conn = db.0.lock().map_err(|e| e.to_string())?;
            let facts = session::session_facts(&conn, &id)?;
            serde_json::to_string_pretty(&facts).map_err(|e| e.to_string())
        }
        "experts_list" => experts_list(st, s("repo")),
        "experts_save" => experts_save(st, &args),
        "experts_delete" => {
            // The agent knows the role id; resolve it to the surrogate within its
            // repo (unless an actual surrogate id was passed). (docs-M4)
            let db = st.app.state::<Db>();
            let id = s("id").ok_or("id required")?;
            let surrogate = {
                let conn = db.0.lock().map_err(|e| e.to_string())?;
                let is_surrogate = conn
                    .query_row("SELECT 1 FROM experts WHERE id = ?1", rusqlite::params![id], |_| Ok(()))
                    .is_ok();
                if is_surrogate {
                    id.clone()
                } else {
                    let repo = resolve_repo_id(&conn, s("repo").as_deref())?;
                    experts::surrogate_id(&conn, repo.as_deref(), &id)
                        .ok_or_else(|| format!("No expert '{id}'."))?
                }
            };
            experts::delete_expert(db, surrogate)?;
            Ok("Deleted.".into())
        }
        "knowledge_add" => knowledge_add(st, &args),
        "knowledge_list" => knowledge_list(st, &args),
        "mcp_servers_list" => {
            let mut names: Vec<String> =
                crate::agent::available_mcp_servers(None).into_iter().map(|(k, _)| k).collect();
            names.sort();
            Ok(if names.is_empty() {
                "No MCP servers found in your Claude config.".into()
            } else {
                format!("MCP servers ({}):\n{}", names.len(), names.join("\n"))
            })
        }
        other => Err(format!("unknown tool '{other}'")),
    };

    Ok(match text {
        Ok(t) => json!({ "content": [{ "type": "text", "text": t }] }),
        Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
    })
}

// ---- loop tools (operate on recipe YAML files, the editable source) ----

fn recipes_dir(app: &AppHandle) -> PathBuf {
    let configured = {
        let db = app.state::<Db>();
        db.0.lock().ok().and_then(|c| settings::get(&c, "recipes_dir"))
    };
    configured
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| recipes::default_recipes_dir(app.clone()).ok().map(PathBuf::from))
        .unwrap_or_default()
}

fn slug(name: &str) -> String {
    let s: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "recipe".into() } else { s }
}

/// All recipe files under the recipes root: the root itself plus each per-repo
/// subfolder (`recipes/<repo>/`). (multi-repo 2b)
fn recipe_files(root: &std::path::Path) -> Vec<PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        if let Ok(entries) = std::fs::read_dir(&d) {
            for e in entries.flatten() {
                let p = e.path();
                let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
                if matches!(ext, "yaml" | "yml" | "json") {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn find_recipe_file(dir: &PathBuf, name: &str) -> Option<PathBuf> {
    let target = slug(name);
    recipe_files(dir).into_iter().find(|p| {
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        stem == name || slug(&stem) == target
    })
}

fn loops_list(st: &McpState) -> Result<String, String> {
    let dir = recipes_dir(&st.app);
    // Show `<repo>/<loop>` for loops in a repo subfolder, else the bare name.
    let mut names: Vec<String> = recipe_files(&dir)
        .into_iter()
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().to_string();
            let sub = p.parent().filter(|d| *d != dir).and_then(|d| d.file_name()).map(|s| s.to_string_lossy().to_string());
            Some(match sub {
                Some(repo) => format!("{repo}/{stem}"),
                None => stem,
            })
        })
        .collect();
    names.sort();
    if names.is_empty() {
        Ok(format!("No loops in {}.", dir.display()))
    } else {
        Ok(format!("Loops ({}):\n{}", names.len(), names.join("\n")))
    }
}

fn loops_get(st: &McpState, name: &str) -> Result<String, String> {
    let dir = recipes_dir(&st.app);
    let path = find_recipe_file(&dir, name).ok_or_else(|| format!("No loop named '{name}'."))?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    // (#22) Warn when the file differs from the imported copy that sessions run.
    let note = match crate::recipe_yaml::parse(&text) {
        Err(e) => format!("\n\n# NOTE: this file does not parse ({e}); sessions run the last valid imported copy. Fix it and loops_save."),
        Ok(file_def) => {
            let imported = {
                let db = st.app.state::<Db>();
                db.0.lock().ok().and_then(|c| {
                    let id = pipeline::list(&c, None).ok()?.into_iter().find(|p| p.name == file_def.name)?.id;
                    pipeline::fetch(&c, &id).ok().map(|p| p.definition)
                })
            };
            match imported {
                None => "\n\n# NOTE: not imported yet — run loops_save (or Reload in the app) before a session can use it.".to_string(),
                Some(def) => {
                    let a = serde_json::to_string(&file_def).unwrap_or_default();
                    let b = serde_json::to_string(&def).unwrap_or_default();
                    if a != b {
                        "\n\n# NOTE: this file differs from the imported copy that sessions run — loops_save (or Reload) to apply your edits.".to_string()
                    } else {
                        String::new()
                    }
                }
            }
        }
    };
    Ok(format!("{text}{note}"))
}

fn loops_save(st: &McpState, name: &str, yaml: &str) -> Result<String, String> {
    // Validate against the recipe model before writing anything.
    let def = crate::recipe_yaml::parse(yaml).map_err(|e| format!("Invalid recipe: {e}"))?;
    // (#28) Warn when a role allows an MCP tool whose server its `mcp:` won't start.
    let mut warns: Vec<String> = Vec::new();
    for r in &def.roles {
        if let Some(list) = &r.mcp {
            for t in &r.allowed_tools {
                if let Some(rest) = t.strip_prefix("mcp__") {
                    let server = rest.split("__").next().unwrap_or(rest);
                    if !list.iter().any(|s| s == server) {
                        warns.push(format!("role '{}' allows '{t}' but its mcp: doesn't start '{server}'", r.id));
                    }
                }
            }
        }
    }
    let dir = recipes_dir(&st.app);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = find_recipe_file(&dir, name).unwrap_or_else(|| dir.join(format!("{}.yaml", slug(name))));
    std::fs::write(&path, yaml).map_err(|e| e.to_string())?;
    // Re-import so the loop is runnable immediately. Only surface import errors
    // that concern *this* file — not unrelated broken recipes in the folder. (M3)
    let res = recipes::import_recipes(st.app.clone(), st.app.state::<Db>(), None)?;
    let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    warns.extend(res.errors.into_iter().filter(|e| !fname.is_empty() && e.contains(fname)));
    let errs = if warns.is_empty() { String::new() } else { format!("\nWarnings: {}", warns.join("; ")) };
    Ok(format!("Saved and imported {}.{errs}", path.display()))
}

fn loops_delete(st: &McpState, name: &str) -> Result<String, String> {
    let dir = recipes_dir(&st.app);
    let path = find_recipe_file(&dir, name).ok_or_else(|| format!("No loop named '{name}'."))?;
    // The recipe's declared name is how it's imported — grab it before deleting so
    // we can also drop the imported copy (else the loop lingers in the DB). (#26)
    let def_name = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| crate::recipe_yaml::parse(&s).ok())
        .map(|d| d.name);
    std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    let also = match def_name {
        Some(n) => {
            let db = st.app.state::<Db>();
            let conn = db.0.lock().map_err(|e| e.to_string())?;
            pipeline::remove_by_name(&conn, &n)?
        }
        None => false,
    };
    Ok(format!(
        "Deleted {}{}.",
        path.display(),
        if also { " and its imported loop" } else { "" }
    ))
}

// ---- session tools ----

async fn sessions_start(
    st: &McpState,
    loop_name: &str,
    task: Option<String>,
    mut vars: std::collections::BTreeMap<String, String>,
    repo: Option<String>,
) -> Result<String, String> {
    let pid = {
        let db = st.app.state::<Db>();
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        // Resolve an optional repo (by label or path) to scope the loop lookup,
        // so same-named loops in different repos don't collide. (multi-repo)
        let repo_id = match repo.as_deref() {
            Some(r) => Some(
                conn.query_row(
                    "SELECT id FROM repos WHERE label = ?1 OR path = ?1",
                    rusqlite::params![r],
                    |x| x.get::<_, String>(0),
                )
                .map_err(|_| format!("No repo named '{r}'. Use the label or path of a registered repo."))?,
            ),
            None => None,
        };
        let matches: Vec<_> = pipeline::list(&conn, repo_id.as_deref())?
            .into_iter()
            .filter(|p| p.name == loop_name)
            .collect();
        if matches.len() > 1 {
            return Err(format!(
                "Multiple loops named '{loop_name}' across repos — pass 'repo' to pick one."
            ));
        }
        matches.into_iter().next().map(|p| p.id)
    }
    .ok_or_else(|| format!("No loop named '{loop_name}'. Use loops_list to see them."))?;
    if let Some(t) = task.filter(|t| !t.trim().is_empty()) {
        vars.insert("task".to_string(), t);
    }
    let sid = run::spawn_session(st.app.clone(), pid, vars).await?;
    Ok(format!("Started session {sid}. Check it with sessions_get id={sid}."))
}

fn sessions_list(st: &McpState, status: Option<String>) -> Result<String, String> {
    let list = session::list_sessions(st.app.state::<Db>())?;
    let filtered: Vec<_> = list
        .into_iter()
        .filter(|s| status.as_deref().map(|st| s.status == st).unwrap_or(true))
        .collect();
    if filtered.is_empty() {
        return Ok("No sessions.".into());
    }
    let lines: Vec<String> = filtered
        .iter()
        .take(60)
        .map(|s| {
            let step = s.current_step_name.clone().unwrap_or_else(|| {
                s.current_step.map(|i| format!("step {}/{}", i + 1, s.total_steps)).unwrap_or_default()
            });
            let cost = if s.cost_usd > 0.0 { format!(" ${:.3}", s.cost_usd) } else { String::new() };
            let label = s.title.clone().unwrap_or_else(|| match &s.task {
                Some(t) => format!("{} · {}", s.name, t),
                None => s.name.clone(),
            });
            format!("{} · {} · {}{} · {}", s.id, s.status, step, cost, label)
        })
        .collect();
    Ok(lines.join("\n"))
}

fn sessions_get(st: &McpState, id: &str) -> Result<String, String> {
    let d = session::get_session(st.app.state::<Db>(), id.to_string())?;
    let step = d
        .current_step
        .and_then(|i| d.snapshot.steps.get(i as usize))
        .map(|s| s.name.clone())
        .unwrap_or_else(|| "—".into());
    let blocked = if d.status == "waiting" {
        " (blocked — needs you; use sessions_continue)"
    } else if d.status == "interrupted" {
        " (stalled — use sessions_resume)"
    } else {
        ""
    };
    let mut out = format!(
        "{} — {}{}\nloop: {}\ncurrent step: {}\ncost: ${:.4} · {} tokens\nsteps:\n",
        d.id, d.status, blocked, d.name, step, d.cost_usd, d.tokens
    );
    for r in d.step_runs.iter().rev().take(8).rev() {
        out.push_str(&format!("  [{}] {} ({})\n", r.status, r.name, r.kind));
    }
    // Tail the most recent step's log for a sense of live activity.
    if let Some(last) = d.step_runs.last() {
        if let Ok(log) = session::read_step_log(st.app.state::<Db>(), last.id.clone()) {
            let tail: Vec<&str> = log.lines().rev().take(25).collect();
            if !tail.is_empty() {
                out.push_str("\nrecent output:\n");
                for l in tail.into_iter().rev() {
                    out.push_str("  ");
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
    }
    Ok(out)
}

// ---- expert + knowledge tools ----

fn experts_list(st: &McpState, repo: Option<String>) -> Result<String, String> {
    let db = st.app.state::<Db>();
    let repo_id = {
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        resolve_repo_id(&conn, repo.as_deref())?
    };
    let xs = experts::list_experts(db, repo_id)?;
    if xs.is_empty() {
        return Ok("No experts yet.".into());
    }
    Ok(xs
        .iter()
        .map(|e| {
            // Show the role id (the recipe reference) + the surrogate for delete.
            format!(
                "{} · {} · model={} · {} · id={}",
                e.role_id,
                e.name,
                e.model.as_deref().unwrap_or("(default)"),
                e.permission_mode,
                e.id
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

fn experts_save(st: &McpState, args: &Value) -> Result<String, String> {
    let g = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    let mcp = args.get("mcp").and_then(Value::as_array).map(|a| {
        a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<String>>()
    });
    let db = st.app.state::<Db>();
    // The expert belongs to the named repo (or the sole one). (docs-H2)
    let repo_id = {
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        resolve_repo_id(&conn, g("repo").as_deref())?
    };
    let expert = Expert {
        id: String::new(), // backend assigns the surrogate; `id` arg is the role
        role_id: g("id").unwrap_or_default(),
        name: g("name").ok_or("name required")?,
        domain: g("domain"),
        system_prompt: g("system_prompt"),
        model: g("model"),
        permission_mode: g("permission").unwrap_or_else(|| "acceptEdits".into()),
        mcp,
        repo_id,
        created_at: String::new(),
    };
    let saved = experts::save_expert(db, expert)?;
    Ok(format!(
        "Saved expert '{}'. A recipe role with id '{}' now inherits its prompt + memory.",
        saved.name, saved.role_id
    ))
}

/// Resolve the knowledge project: an expert's memory bucket, or a plain project.
/// Resolve an optional `repo` arg (label or path) to a repo id; `None` falls back
/// to the single registered repo (so single-repo users needn't pass it).
fn resolve_repo_id(conn: &rusqlite::Connection, repo: Option<&str>) -> Result<Option<String>, String> {
    match repo {
        Some(r) => conn
            .query_row("SELECT id FROM repos WHERE label = ?1 OR path = ?1", rusqlite::params![r], |x| x.get::<_, String>(0))
            .map(Some)
            .map_err(|_| format!("No repo named '{r}'. Use a registered repo's label or path.")),
        None => Ok(crate::repos::sole_repo(conn)),
    }
}

/// The knowledge project key for a `knowledge_*` call: for `expert` (a role id),
/// the expert's surrogate memory key *in its repo* — so seeded memory lands where
/// runtime retrieval reads it; else the literal `project` (default "default"). (docs-H1)
fn knowledge_project(conn: &rusqlite::Connection, args: &Value) -> Result<String, String> {
    if let Some(role) = args.get("expert").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let repo = resolve_repo_id(conn, args.get("repo").and_then(Value::as_str))?;
        let sid = experts::surrogate_id(conn, repo.as_deref(), role)
            .ok_or_else(|| format!("No expert '{role}' in that repo — create it with experts_save first."))?;
        Ok(experts::memory_key(&sid))
    } else {
        Ok(args.get("project").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("default").to_string())
    }
}

fn knowledge_add(st: &McpState, args: &Value) -> Result<String, String> {
    let g = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    let project = {
        let db = st.app.state::<Db>();
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        knowledge_project(&conn, args)?
    };
    let weight = args.get("weight").and_then(Value::as_f64);
    knowledge::add_knowledge(
        st.app.state::<Db>(),
        project.clone(),
        g("kind").unwrap_or_else(|| "pref".into()),
        g("title").ok_or("title required")?,
        g("body").ok_or("body required")?,
        g("tags").unwrap_or_default(),
        weight,
    )?;
    Ok(format!("Added to {project}."))
}

fn knowledge_list(st: &McpState, args: &Value) -> Result<String, String> {
    let project = {
        let db = st.app.state::<Db>();
        let conn = db.0.lock().map_err(|e| e.to_string())?;
        knowledge_project(&conn, args)?
    };
    let entries = knowledge::list_knowledge(st.app.state::<Db>(), project.clone())?;
    if entries.is_empty() {
        return Ok(format!("No entries in {project}."));
    }
    Ok(entries
        .iter()
        .map(|e| format!("[{}] {}{}", e.kind, e.title, if e.tags.is_empty() { String::new() } else { format!("  ({})", e.tags) }))
        .collect::<Vec<_>>()
        .join("\n"))
}
