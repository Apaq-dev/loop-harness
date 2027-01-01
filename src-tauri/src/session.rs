//! Session + step-run persistence.
//!
//! A session is one execution of a pipeline. These connection-level write
//! helpers are used by the runner (M3); read/history/detail queries and
//! reboot-survival handling are added in M4.

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::Serialize;
use uuid::Uuid;

use crate::db::Db;
use crate::model::PipelineDefinition;

pub(crate) fn create_session(
    conn: &Connection,
    pipeline_id: Option<&str>,
    snapshot_json: &str,
    working_dir: Option<&str>,
    repo_id: Option<&str>,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO sessions
            (id, pipeline_id, pipeline_snapshot_json, status, current_step, working_dir, repo_id, started_at)
         VALUES (?1, ?2, ?3, 'running', 0, ?4, ?5, ?6)",
        params![id, pipeline_id, snapshot_json, working_dir, repo_id, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

/// Store the run's variables (JSON) so an interrupted session can be resumed
/// with the same `{{var}}` bindings.
pub(crate) fn set_run_vars(conn: &Connection, session_id: &str, vars_json: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET run_vars_json = ?2 WHERE id = ?1",
        params![session_id, vars_json],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Checkpoint (or clear, with `None`) the in-progress loop state for resume.
pub(crate) fn set_resume_state(
    conn: &Connection,
    session_id: &str,
    state_json: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET resume_state_json = ?2 WHERE id = ?1",
        params![session_id, state_json],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Everything needed to resume a session: (status, snapshot_json, working_dir,
/// current_step, run_vars_json, resume_state_json).
pub(crate) fn load_for_resume(
    conn: &Connection,
    session_id: &str,
) -> Result<(String, String, Option<String>, i64, Option<String>, Option<String>), String> {
    conn.query_row(
        "SELECT status, pipeline_snapshot_json, working_dir, current_step, run_vars_json,
                resume_state_json
         FROM sessions WHERE id = ?1",
        params![session_id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        },
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => format!("Session '{session_id}' not found"),
        other => other.to_string(),
    })
}

pub(crate) fn set_current_step(
    conn: &Connection,
    session_id: &str,
    step: i64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET current_step = ?2 WHERE id = ?1",
        params![session_id, step],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn set_status(conn: &Connection, session_id: &str, status: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET status = ?2 WHERE id = ?1",
        params![session_id, status],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Set (or clear, with an empty string) a session's explicit title. (#33)
pub(crate) fn set_title(conn: &Connection, session_id: &str, title: &str) -> Result<(), String> {
    let t = title.trim();
    let val: Option<&str> = if t.is_empty() { None } else { Some(t) };
    conn.execute("UPDATE sessions SET title = ?2 WHERE id = ?1", params![session_id, val])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Rename a session (empty title reverts to the default). (#33)
#[tauri::command]
pub fn rename_session(state: tauri::State<'_, Db>, id: String, title: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    set_title(&conn, &id, &title)
}

/// Persist what the developer entered at a `wait` checkpoint — the text and
/// whether it was Approve or Request-changes — on that step run, as
/// `{approved,text}` JSON, so it survives into the facts file + history. (#31)
pub(crate) fn set_step_note(
    conn: &Connection,
    step_run_id: &str,
    approved: Option<bool>,
    text: &str,
) -> Result<(), String> {
    let note = serde_json::json!({ "approved": approved, "text": text }).to_string();
    conn.execute(
        "UPDATE step_runs SET note = ?2 WHERE id = ?1",
        params![step_run_id, note],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Version of the `.loop/session.json` / `sessions_facts` contract. Bump when
/// the shape changes so recipes can guard against it. (#31)
pub const FACTS_SCHEMA: u32 = 1;

/// A session's own facts, assembled from the DB — the single source rendered
/// to both `.loop/session.json` and the `sessions_facts` MCP tool. (#31)
#[derive(Serialize)]
pub struct SessionFacts {
    pub schema: u32,
    pub session_id: String,
    pub name: String,
    pub title: Option<String>,
    pub task: Option<String>,
    pub branch: Option<String>,
    pub status: String,
    pub working_dir: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
    pub steps: Vec<StepFact>,
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Serialize)]
pub struct StepFact {
    pub step_index: i64,
    pub name: String,
    pub kind: String,
    pub round: i64,
    pub status: String,
    pub exit_code: Option<i64>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
    pub log: Option<String>,
}

#[derive(Serialize)]
pub struct Checkpoint {
    pub step_name: String,
    /// true = Approve, false = Request changes, null = unknown/legacy.
    pub approved: Option<bool>,
    pub text: String,
}

/// Assemble a session's facts from the DB. Used by the `.loop/session.json`
/// writer and the `sessions_facts` MCP tool, so both stay in sync. (#31)
pub(crate) fn session_facts(conn: &Connection, id: &str) -> Result<SessionFacts, String> {
    let (title, status, working_dir, started_at, ended_at, snapshot_json, run_vars_json, cost_usd, tokens) =
        conn.query_row(
            "SELECT title, status, working_dir, started_at, ended_at,
                    pipeline_snapshot_json, run_vars_json, cost_usd, tokens
             FROM sessions WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, f64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => format!("Session '{id}' not found"),
            other => other.to_string(),
        })?;

    let name = serde_json::from_str::<PipelineDefinition>(&snapshot_json)
        .map(|d| d.name)
        .unwrap_or_else(|_| "(unknown)".into());
    let task = run_vars_json
        .as_deref()
        .and_then(|j| serde_json::from_str::<std::collections::BTreeMap<String, String>>(j).ok())
        .and_then(|m| m.get("task").cloned())
        .map(|t| t.lines().next().unwrap_or("").trim().to_string())
        .filter(|t| !t.is_empty());
    let branch = working_dir.as_deref().and_then(|d| {
        let base = std::path::Path::new(d).file_name()?.to_str()?;
        (base.len() >= 32).then(|| format!("loop/{}", &base[..8]))
    });

    let mut stmt = conn
        .prepare(
            "SELECT step_index, name, kind, iteration, status, exit_code,
                    started_at, ended_at, cost_usd, tokens, log_path, note
             FROM step_runs WHERE session_id = ?1 ORDER BY started_at ASC",
        )
        .map_err(|e| e.to_string())?;
    let mut steps = Vec::new();
    let mut checkpoints = Vec::new();
    let rows = stmt
        .query_map(params![id], |row| {
            let name: String = row.get(1)?;
            let note: Option<String> = row.get(11)?;
            if let Some(n) = note.as_deref() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(n) {
                    checkpoints.push(Checkpoint {
                        step_name: name.clone(),
                        approved: v.get("approved").and_then(serde_json::Value::as_bool),
                        text: v.get("text").and_then(serde_json::Value::as_str).unwrap_or("").to_string(),
                    });
                }
            }
            Ok(StepFact {
                step_index: row.get(0)?,
                name,
                kind: row.get(2)?,
                round: row.get(3)?,
                status: row.get(4)?,
                exit_code: row.get(5)?,
                started_at: row.get(6)?,
                ended_at: row.get(7)?,
                cost_usd: row.get(8)?,
                tokens: row.get(9)?,
                log: row.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?;
    for r in rows {
        steps.push(r.map_err(|e| e.to_string())?);
    }

    Ok(SessionFacts {
        schema: FACTS_SCHEMA,
        session_id: id.to_string(),
        name,
        title,
        task,
        branch,
        status,
        working_dir,
        started_at,
        ended_at,
        cost_usd,
        tokens,
        steps,
        checkpoints,
    })
}

pub(crate) fn set_agent_session_id(
    conn: &Connection,
    session_id: &str,
    agent_session_id: &str,
) -> Result<(), String> {
    conn.execute(
        "UPDATE sessions SET agent_session_id = ?2 WHERE id = ?1",
        params![session_id, agent_session_id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) fn finish_session(
    conn: &Connection,
    session_id: &str,
    status: &str,
) -> Result<(), String> {
    let now = Utc::now().to_rfc3339();
    // Roll up spend from the leaf step runs (container rows store 0) so the
    // session carries an authoritative total even across a resume.
    conn.execute(
        "UPDATE sessions SET status = ?2, ended_at = ?3,
             cost_usd = (SELECT COALESCE(SUM(cost_usd), 0) FROM step_runs WHERE session_id = ?1),
             tokens   = (SELECT COALESCE(SUM(tokens), 0)   FROM step_runs WHERE session_id = ?1)
         WHERE id = ?1",
        params![session_id, status, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_step_run(
    conn: &Connection,
    session_id: &str,
    step_index: i64,
    iteration: i64,
    name: &str,
    kind: &str,
    step_id: &str,
) -> Result<String, String> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO step_runs
            (id, session_id, step_index, iteration, name, kind, step_id, status, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'running', ?8)",
        params![id, session_id, step_index, iteration, name, kind, step_id, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

pub(crate) fn finish_step_run(
    conn: &Connection,
    step_run_id: &str,
    status: &str,
    exit_code: Option<i32>,
    log_path: Option<&str>,
    cost_usd: f64,
    tokens: u64,
) -> Result<(), String> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE step_runs SET status = ?2, exit_code = ?3, log_path = ?4, ended_at = ?5,
             cost_usd = ?6, tokens = ?7 WHERE id = ?1",
        params![step_run_id, status, exit_code, log_path, now, cost_usd, tokens as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Insert an artifact, replacing any existing one with the same stored `path`
/// (so re-capturing the same file keeps a single, latest row). (#29)
pub(crate) fn upsert_artifact(
    conn: &Connection,
    session_id: &str,
    step_run_id: Option<&str>,
    kind: &str,
    path: &str,
    meta_json: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM artifacts WHERE session_id = ?1 AND path = ?2",
        params![session_id, path],
    )
    .map_err(|e| e.to_string())?;
    insert_artifact(conn, session_id, step_run_id, kind, path, meta_json)
}

pub(crate) fn insert_artifact(
    conn: &Connection,
    session_id: &str,
    step_run_id: Option<&str>,
    kind: &str,
    path: &str,
    meta_json: Option<&str>,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO artifacts (id, session_id, step_run_id, kind, path, meta_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Uuid::new_v4().to_string(),
            session_id,
            step_run_id,
            kind,
            path,
            meta_json
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Reboot-survival: any session/step left `running`/`waiting` when the app last
/// exited lost its in-memory driver, so mark it `interrupted` on startup.
/// Returns the ids of the sessions just flagged — candidates for auto-resume.
pub(crate) fn mark_interrupted(conn: &Connection) -> anyhow::Result<Vec<String>> {
    let now = Utc::now().to_rfc3339();
    let ids: Vec<String> = {
        let mut stmt =
            conn.prepare("SELECT id FROM sessions WHERE status IN ('running', 'waiting')")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    conn.execute(
        "UPDATE sessions SET status = 'interrupted', ended_at = ?1
         WHERE status IN ('running', 'waiting')",
        params![now],
    )?;
    conn.execute(
        "UPDATE step_runs SET status = 'interrupted', ended_at = ?1 WHERE status = 'running'",
        params![now],
    )?;
    Ok(ids)
}

// ---- Read side (history + detail) ----

#[derive(Serialize)]
pub struct SessionSummary {
    pub id: String,
    pub pipeline_id: Option<String>,
    pub name: String,
    /// Explicit title (renamed or run-set via `.loop/title.txt`); overrides name.
    pub title: Option<String>,
    /// The task the session was launched with (first line), for display + search.
    pub task: Option<String>,
    /// The session worktree's branch, for display + search.
    pub branch: Option<String>,
    /// The registered repo this session ran against (id + label), for the
    /// global dashboard's repo pill + filter. (multi-repo)
    pub repo_id: Option<String>,
    pub repo: Option<String>,
    pub kind: String,
    pub status: String,
    pub current_step: Option<i64>,
    pub total_steps: usize,
    /// Name of the step the run is currently on (minimal "what it's doing").
    pub current_step_name: Option<String>,
    pub run_count: i64,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
}

#[derive(Serialize)]
pub struct StepRunRecord {
    pub id: String,
    pub step_id: Option<String>,
    pub step_index: i64,
    pub iteration: i64,
    pub name: String,
    pub kind: String,
    pub status: String,
    pub exit_code: Option<i64>,
    pub log_path: Option<String>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
}

#[derive(Serialize)]
pub struct ArtifactRecord {
    pub id: String,
    pub step_run_id: Option<String>,
    pub kind: String,
    pub path: String,
    pub meta_json: Option<String>,
}

#[derive(Serialize)]
pub struct SessionDetail {
    pub id: String,
    pub pipeline_id: Option<String>,
    pub name: String,
    pub status: String,
    pub working_dir: Option<String>,
    /// Current git branch of the working dir (the session's worktree), if any.
    pub branch: Option<String>,
    pub current_step: Option<i64>,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub cost_usd: f64,
    pub tokens: i64,
    /// The config snapshot the run used (reproducibility).
    pub snapshot: PipelineDefinition,
    pub step_runs: Vec<StepRunRecord>,
    pub artifacts: Vec<ArtifactRecord>,
}

fn sessions(conn: &Connection) -> Result<Vec<SessionSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.id, s.pipeline_id, s.status, s.current_step, s.started_at, s.ended_at,
                    s.pipeline_snapshot_json, s.kind,
                    (SELECT COUNT(*) FROM step_runs r WHERE r.session_id = s.id),
                    s.cost_usd, s.tokens, s.title, s.run_vars_json, s.working_dir,
                    s.repo_id, (SELECT label FROM repos WHERE repos.id = s.repo_id)
             FROM sessions s ORDER BY s.started_at DESC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let snapshot: String = row.get(6)?;
            let current_step: Option<i64> = row.get(3)?;
            // Parse the snapshot ONCE per row (not 3×) — this list is polled.
            let def = serde_json::from_str::<PipelineDefinition>(&snapshot).ok();
            let name = def.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "(unknown)".into());
            let total_steps = def.as_ref().map(|d| d.steps.len()).unwrap_or(0);
            let current_step_name = current_step
                .filter(|i| *i >= 0)
                .and_then(|i| def.as_ref().and_then(|d| d.steps.get(i as usize).map(|s| s.name.clone())));
            // Task (first line) from the launch vars; branch from the worktree dir.
            let task = row
                .get::<_, Option<String>>(12)?
                .and_then(|j| serde_json::from_str::<std::collections::BTreeMap<String, String>>(&j).ok())
                .and_then(|m| m.get("task").cloned())
                .map(|t| t.lines().next().unwrap_or("").trim().to_string())
                .filter(|t| !t.is_empty());
            let branch = row.get::<_, Option<String>>(13)?.and_then(|d| {
                std::path::Path::new(&d)
                    .file_name()
                    .and_then(|b| b.to_str())
                    .filter(|b| b.len() >= 32)
                    .map(|b| format!("loop/{}", &b[..8]))
            });
            Ok(SessionSummary {
                id: row.get(0)?,
                pipeline_id: row.get(1)?,
                name,
                title: row.get(11)?,
                task,
                branch,
                repo_id: row.get(14)?,
                repo: row.get(15)?,
                kind: row.get(7)?,
                status: row.get(2)?,
                current_step,
                total_steps,
                current_step_name,
                started_at: row.get(4)?,
                ended_at: row.get(5)?,
                run_count: row.get(8)?,
                cost_usd: row.get(9)?,
                tokens: row.get(10)?,
            })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

fn session_detail(conn: &Connection, id: &str) -> Result<SessionDetail, String> {
    let (pipeline_id, status, working_dir, current_step, started_at, ended_at, snapshot_json, cost_usd, tokens) =
        conn.query_row(
            "SELECT pipeline_id, status, working_dir, current_step, started_at, ended_at,
                    pipeline_snapshot_json, cost_usd, tokens
             FROM sessions WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, f64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => format!("Session '{id}' not found"),
            other => other.to_string(),
        })?;

    let snapshot: PipelineDefinition =
        serde_json::from_str(&snapshot_json).map_err(|e| e.to_string())?;

    let mut stmt = conn
        .prepare(
            "SELECT id, step_index, iteration, name, kind, status, exit_code, log_path,
                    started_at, ended_at, cost_usd, tokens, step_id
             FROM step_runs WHERE session_id = ?1 ORDER BY started_at ASC",
        )
        .map_err(|e| e.to_string())?;
    let step_runs = stmt
        .query_map(params![id], |row| {
            Ok(StepRunRecord {
                id: row.get(0)?,
                step_index: row.get(1)?,
                iteration: row.get(2)?,
                name: row.get(3)?,
                kind: row.get(4)?,
                status: row.get(5)?,
                exit_code: row.get(6)?,
                log_path: row.get(7)?,
                started_at: row.get(8)?,
                ended_at: row.get(9)?,
                cost_usd: row.get(10)?,
                tokens: row.get(11)?,
                step_id: row.get(12)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    let mut astmt = conn
        .prepare(
            "SELECT id, step_run_id, kind, path, meta_json FROM artifacts
             WHERE session_id = ?1 ORDER BY rowid ASC",
        )
        .map_err(|e| e.to_string())?;
    let artifacts = astmt
        .query_map(params![id], |row| {
            Ok(ArtifactRecord {
                id: row.get(0)?,
                step_run_id: row.get(1)?,
                kind: row.get(2)?,
                path: row.get(3)?,
                meta_json: row.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    // Derive the worktree branch from its folder name instead of spawning `git`
    // per detail open — process spawns are costly on Windows (+ AV scanning). Our
    // worktree dirs are named with a uuid and branched `loop/<first 8>`; a
    // non-worktree dir (ran in the base repo) just shows no branch. (#1)
    let branch = working_dir.as_deref().and_then(|d| {
        let base = std::path::Path::new(d).file_name()?.to_str()?;
        (base.len() >= 32).then(|| format!("loop/{}", &base[..8]))
    });

    Ok(SessionDetail {
        id: id.to_string(),
        pipeline_id,
        name: snapshot.name.clone(),
        status,
        working_dir,
        branch,
        current_step,
        started_at,
        ended_at,
        cost_usd,
        tokens,
        snapshot,
        step_runs,
        artifacts,
    })
}

fn log_path_of(conn: &Connection, step_run_id: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT log_path FROM step_runs WHERE id = ?1",
        params![step_run_id],
        |row| row.get(0),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => format!("Step run '{step_run_id}' not found"),
        other => other.to_string(),
    })
}

fn artifact_path_of(conn: &Connection, artifact_id: &str) -> Result<String, String> {
    conn.query_row(
        "SELECT path FROM artifacts WHERE id = ?1",
        params![artifact_id],
        |row| row.get(0),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => format!("Artifact '{artifact_id}' not found"),
        other => other.to_string(),
    })
}

// ---- Tauri command wrappers ----

#[tauri::command]
pub fn list_sessions(state: tauri::State<'_, Db>) -> Result<Vec<SessionSummary>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    sessions(&conn)
}

#[tauri::command]
pub fn get_session(state: tauri::State<'_, Db>, id: String) -> Result<SessionDetail, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    session_detail(&conn, &id)
}

/// Read a step's captured output from its on-disk log file.
#[tauri::command]
pub fn read_step_log(state: tauri::State<'_, Db>, step_run_id: String) -> Result<String, String> {
    let path = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        log_path_of(&conn, &step_run_id)?
    };
    match path {
        Some(p) => std::fs::read_to_string(&p).or_else(|_| Ok(String::new())),
        None => Ok(String::new()),
    }
}

/// Open a path in the user's editor (configurable via the `editor_cmd` setting,
/// default `code`). Used for the session's worktree.
#[tauri::command]
pub fn open_in_editor(state: tauri::State<'_, Db>, path: String) -> Result<(), String> {
    let editor = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        crate::settings::get(&conn, "editor_cmd").unwrap_or_else(|| "code".to_string())
    };
    std::process::Command::new(&editor)
        .arg(&path)
        .spawn()
        .map_err(|e| format!("Couldn't launch '{editor}': {e}. Set editor_cmd in Settings."))?;
    Ok(())
}

/// Fetch (status, working_dir) for a session, erroring if it's missing.
fn status_and_wd(conn: &Connection, id: &str) -> Result<(String, Option<String>), String> {
    conn.query_row(
        "SELECT status, working_dir FROM sessions WHERE id = ?1",
        params![id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => format!("Session '{id}' not found"),
        other => other.to_string(),
    })
}

/// Delete a session: its worktree + branch, its on-disk logs/diffs/artifacts, and
/// its DB rows (step_runs + artifacts cascade). A live session is stopped first
/// (cancel + wake any checkpoint), then removed once it settles. (#2/#32)
#[tauri::command]
pub async fn delete_session(
    app: tauri::AppHandle,
    state: tauri::State<'_, Db>,
    id: String,
) -> Result<(), String> {
    use tauri::Manager;
    let mut status = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        status_and_wd(&conn, &id)?.0
    };
    if status == "running" || status == "waiting" {
        // Auto-stop, then wait for it to settle (a checkpoint ends promptly; a
        // long running step may not — then ask to retry).
        let _ = crate::run::stop_session(app.clone(), id.clone());
        for _ in 0..40 {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            status = {
                let conn = state.0.lock().map_err(|e| e.to_string())?;
                status_and_wd(&conn, &id)?.0
            };
            if status != "running" && status != "waiting" {
                break;
            }
        }
        if status == "running" || status == "waiting" {
            return Err("Couldn't stop it in time (mid-step) — try delete again in a moment.".into());
        }
    }
    let working_dir = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        status_and_wd(&conn, &id)?.1
    };
    if let Some(d) = working_dir.as_deref() {
        let p = std::path::Path::new(d);
        if crate::git::is_repo(p) {
            let _ = crate::git::remove_worktree(p);
        }
    }
    if let Ok(app_data) = app.path().app_data_dir() {
        let _ = std::fs::remove_dir_all(app_data.join("sessions").join(&id));
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM sessions WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Prune a finished session's intermediate step runs: for each step, keep only
/// the latest iteration (the one that passed / was last), deleting older
/// iterations' rows + their on-disk logs. Artifacts (incl. the diff) are kept by
/// detaching them from pruned rows first. Returns how many step runs were pruned.
/// Refuses while the session is live. (#7)
#[tauri::command]
pub fn prune_session(state: tauri::State<'_, Db>, id: String) -> Result<usize, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let (status, _) = status_and_wd(&conn, &id)?;
    if status == "running" || status == "waiting" {
        return Err("Stop the session before pruning it.".into());
    }
    let rows: Vec<(String, i64, i64, Option<String>)> = {
        let mut stmt = conn
            .prepare("SELECT id, step_index, iteration, log_path FROM step_runs WHERE session_id = ?1")
            .map_err(|e| e.to_string())?;
        let r = stmt
            .query_map(params![id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Option<String>>(3)?))
            })
            .map_err(|e| e.to_string())?;
        r.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())?
    };
    // Highest iteration seen per step_index = the one to keep.
    let mut max_it: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for (_, idx, it, _) in &rows {
        let e = max_it.entry(*idx).or_insert(*it);
        if *it > *e {
            *e = *it;
        }
    }
    let mut pruned = 0usize;
    for (srid, idx, it, log) in &rows {
        if *it < *max_it.get(idx).unwrap_or(it) {
            if let Some(p) = log {
                let _ = std::fs::remove_file(p);
            }
            let _ = conn.execute("UPDATE artifacts SET step_run_id = NULL WHERE step_run_id = ?1", params![srid]);
            conn.execute("DELETE FROM step_runs WHERE id = ?1", params![srid])
                .map_err(|e| e.to_string())?;
            pruned += 1;
        }
    }
    Ok(pruned)
}

/// Remove a finished session's worktree + branch but keep the session record
/// (its diff is already captured). Refuses while the session is live. (#3)
#[tauri::command]
pub fn cleanup_worktree(state: tauri::State<'_, Db>, id: String) -> Result<(), String> {
    let (status, working_dir) = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        status_and_wd(&conn, &id)?
    };
    if status == "running" || status == "waiting" {
        return Err("Stop the session before cleaning its worktree.".into());
    }
    let d = working_dir.ok_or("This session has no worktree.")?;
    let p = std::path::Path::new(&d);
    if !crate::git::is_repo(p) {
        return Err("The worktree is already gone.".into());
    }
    crate::git::remove_worktree(p)?;
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let _ = conn.execute("UPDATE sessions SET working_dir = NULL WHERE id = ?1", params![id]);
    Ok(())
}

#[tauri::command]
pub fn read_artifact(state: tauri::State<'_, Db>, artifact_id: String) -> Result<String, String> {
    let path = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        artifact_path_of(&conn, &artifact_id)?
    };
    std::fs::read_to_string(&path).or_else(|_| Ok(String::new()))
}

/// Read a binary artifact (e.g. a PNG) as base64, for the UI to build a data URL.
#[tauri::command]
pub fn read_artifact_b64(state: tauri::State<'_, Db>, artifact_id: String) -> Result<String, String> {
    let path = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        artifact_path_of(&conn, &artifact_id)?
    };
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    Ok(crate::artifacts::b64(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn
    }

    fn snapshot() -> String {
        serde_json::json!({
            "name": "demo",
            "env": {},
            "roles": [],
            "steps": [ { "id": "s1", "name": "build", "kind": { "type": "command", "command": "x", "shell": "auto", "env": {}, "success": { "match": "exit_zero" } } } ]
        })
        .to_string()
    }

    #[test]
    fn list_and_detail() {
        let conn = mem();
        let sid = create_session(&conn, None, &snapshot(), Some("/tmp"), None).unwrap();
        let run = start_step_run(&conn, &sid, 0, 0, "build", "command", "sx").unwrap();
        finish_step_run(&conn, &run, "passed", Some(0), Some("/tmp/x.log"), 0.0, 0).unwrap();
        finish_session(&conn, &sid, "completed").unwrap();

        let list = sessions(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "demo");
        assert_eq!(list[0].total_steps, 1);
        assert_eq!(list[0].run_count, 1);
        assert_eq!(list[0].status, "completed");

        let detail = session_detail(&conn, &sid).unwrap();
        assert_eq!(detail.step_runs.len(), 1);
        assert_eq!(detail.step_runs[0].status, "passed");
        assert_eq!(detail.step_runs[0].exit_code, Some(0));
        assert_eq!(log_path_of(&conn, &run).unwrap().as_deref(), Some("/tmp/x.log"));
    }

    #[test]
    fn facts_expose_steps_and_checkpoints() {
        let conn = mem();
        let sid = create_session(&conn, None, &snapshot(), Some("/tmp"), None).unwrap();
        let build = start_step_run(&conn, &sid, 0, 0, "build", "command", "sx").unwrap();
        finish_step_run(&conn, &build, "passed", Some(0), Some("/tmp/x.log"), 0.02, 1500).unwrap();
        // A checkpoint where the dev requested changes with feedback.
        let wait = start_step_run(&conn, &sid, 1, 0, "review", "wait", "sw").unwrap();
        set_step_note(&conn, &wait, Some(false), "tighten the error message").unwrap();
        finish_step_run(&conn, &wait, "failed", None, None, 0.0, 0).unwrap();
        finish_session(&conn, &sid, "completed").unwrap();

        let f = session_facts(&conn, &sid).unwrap();
        assert_eq!(f.schema, FACTS_SCHEMA);
        assert_eq!(f.session_id, sid);
        assert_eq!(f.name, "demo");
        assert_eq!(f.status, "completed");
        assert_eq!(f.steps.len(), 2);
        assert_eq!(f.steps[0].name, "build");
        assert_eq!(f.steps[0].log.as_deref(), Some("/tmp/x.log"));
        assert!((f.cost_usd - 0.02).abs() < 1e-9);
        assert_eq!(f.checkpoints.len(), 1);
        assert_eq!(f.checkpoints[0].approved, Some(false));
        assert_eq!(f.checkpoints[0].text, "tighten the error message");

        // It serialises (the file + MCP contract).
        assert!(serde_json::to_string(&f).unwrap().contains("\"checkpoints\""));
    }

    #[test]
    fn interrupted_on_reboot() {
        let conn = mem();
        let sid = create_session(&conn, None, &snapshot(), None, None).unwrap();
        let run = start_step_run(&conn, &sid, 0, 0, "build", "command", "sx").unwrap();
        // Simulates a crash: session + step left "running".
        mark_interrupted(&conn).unwrap();

        assert_eq!(sessions(&conn).unwrap()[0].status, "interrupted");
        let detail = session_detail(&conn, &sid).unwrap();
        assert_eq!(detail.status, "interrupted");
        assert_eq!(detail.step_runs[0].status, "interrupted");
        let _ = run;
    }

    #[test]
    fn waiting_sessions_are_interrupted_on_reboot() {
        let conn = mem();
        let sid = create_session(&conn, None, &snapshot(), None, None).unwrap();
        // Paused at a checkpoint when the app exited.
        set_status(&conn, &sid, "waiting").unwrap();
        mark_interrupted(&conn).unwrap();
        assert_eq!(session_detail(&conn, &sid).unwrap().status, "interrupted");
    }

    #[test]
    fn cost_rolls_up_and_resume_state_round_trips() {
        let conn = mem();
        let sid = create_session(&conn, None, &snapshot(), Some("/repo"), None).unwrap();
        set_run_vars(&conn, &sid, r#"{"task":"do X"}"#).unwrap();
        set_current_step(&conn, &sid, 1).unwrap();

        // Two leaf steps with spend + one zero-cost container row.
        let a = start_step_run(&conn, &sid, 0, 0, "agent", "agent", "a1").unwrap();
        finish_step_run(&conn, &a, "passed", None, None, 0.03, 1200).unwrap();
        let b = start_step_run(&conn, &sid, 1, 0, "agent", "agent", "a2").unwrap();
        finish_step_run(&conn, &b, "passed", None, None, 0.05, 800).unwrap();
        let c = start_step_run(&conn, &sid, 1, 0, "loop", "loop", "l1").unwrap();
        finish_step_run(&conn, &c, "passed", None, None, 0.0, 0).unwrap();
        finish_session(&conn, &sid, "completed").unwrap();

        let detail = session_detail(&conn, &sid).unwrap();
        assert!((detail.cost_usd - 0.08).abs() < 1e-9);
        assert_eq!(detail.tokens, 2000);
        assert_eq!(sessions(&conn).unwrap()[0].tokens, 2000);

        // Resume state is recoverable.
        let (status, snap, wd, step, vars, _rs) = load_for_resume(&conn, &sid).unwrap();
        assert_eq!(status, "completed");
        assert!(snap.contains("demo"));
        assert_eq!(wd.as_deref(), Some("/repo"));
        assert_eq!(step, 1);
        assert_eq!(vars.as_deref(), Some(r#"{"task":"do X"}"#));
    }
}
