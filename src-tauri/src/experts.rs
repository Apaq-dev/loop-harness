//! Experts: persistent, named roles (business-logic, code-style, Liquibase…)
//! with a system prompt and accumulating memory. Memory is stored in the
//! knowledge table under `project_id = "expert:<id>"`; when a recipe step's
//! role id matches an expert, the runner injects the expert's prompt + the
//! most relevant memory.

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::db::Db;
use crate::knowledge;

#[derive(Serialize, Deserialize, Clone)]
pub struct Expert {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default = "default_permission")]
    pub permission_mode: String,
    /// Default MCP servers a matching role inherits when it omits `mcp:`. (#28)
    #[serde(default)]
    pub mcp: Option<Vec<String>>,
    /// The repo this expert belongs to (NULL = applies to any repo, legacy). The
    /// role-id convention means ids must stay globally unique until a composite
    /// (repo,role) identity lands. (multi-repo 2a)
    #[serde(default)]
    pub repo_id: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

fn default_permission() -> String {
    "acceptEdits".to_string()
}

/// Knowledge project key for an expert's memory.
pub fn memory_key(expert_id: &str) -> String {
    format!("expert:{expert_id}")
}

/// The `model` + `permission` a matching expert contributes as defaults to a
/// recipe role that leaves them unset. (#20)
#[allow(clippy::type_complexity)]
pub(crate) fn role_defaults(
    conn: &Connection,
    repo_id: Option<&str>,
    role_id: &str,
) -> Option<(Option<String>, Option<crate::model::PermissionMode>, Option<Vec<String>>)> {
    use crate::model::PermissionMode;
    let expert = conn
        .query_row(
            &format!("SELECT {COLS} FROM experts WHERE id = ?1 {REPO_FILTER}"),
            params![role_id, repo_id],
            row,
        )
        .ok()?;
    let perm = match expert.permission_mode.as_str() {
        "plan" => Some(PermissionMode::Plan),
        "default" => Some(PermissionMode::Default),
        "bypassPermissions" => Some(PermissionMode::BypassPermissions),
        "acceptEdits" => Some(PermissionMode::AcceptEdits),
        _ => None,
    };
    let model = expert.model.clone().filter(|m| !m.trim().is_empty());
    Some((model, perm, expert.mcp.clone()))
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Expert> {
    Ok(Expert {
        id: r.get(0)?,
        name: r.get(1)?,
        domain: r.get(2)?,
        system_prompt: r.get(3)?,
        model: r.get(4)?,
        permission_mode: r.get(5)?,
        mcp: r
            .get::<_, Option<String>>(6)?
            .and_then(|s| serde_json::from_str(&s).ok()),
        repo_id: r.get(7)?,
        created_at: r.get(8)?,
    })
}

const COLS: &str = "id, name, domain, system_prompt, model, permission_mode, mcp_json, repo_id, created_at";

/// SQL fragment: this expert applies to `repo` (or is a legacy repo-less one).
/// `?2` bound to the repo id (or NULL to match any).
const REPO_FILTER: &str = "AND (?2 IS NULL OR repo_id = ?2 OR repo_id IS NULL)";

/// Build the injectable context for an agent step whose role matches an expert:
/// the expert's system prompt followed by its most relevant memory.
pub(crate) fn context_for(conn: &Connection, repo_id: Option<&str>, role_id: &str, query: &str) -> Option<String> {
    let expert = conn
        .query_row(
            &format!("SELECT {COLS} FROM experts WHERE id = ?1 {REPO_FILTER}"),
            params![role_id, repo_id],
            row,
        )
        .ok()?;
    let mut out = String::new();
    if let Some(sp) = expert.system_prompt.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("# Expert: {}\n{}\n", expert.name, sp));
    }
    let mem = knowledge::retrieve(conn, &memory_key(role_id), query, 6).unwrap_or_default();
    if let Some(block) = knowledge::format_for_prompt(&mem) {
        out.push_str("\n");
        out.push_str(&block);
    }
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

// ---- commands ----

#[tauri::command]
pub fn list_experts(state: tauri::State<'_, Db>) -> Result<Vec<Expert>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(&format!("SELECT {COLS} FROM experts ORDER BY name"))
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], row).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_expert(state: tauri::State<'_, Db>, expert: Expert) -> Result<Expert, String> {
    if expert.name.trim().is_empty() {
        return Err("Expert name is required".into());
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let id = if expert.id.trim().is_empty() {
        Uuid::new_v4().to_string()
    } else {
        expert.id.clone()
    };
    let created_at = if expert.created_at.is_empty() {
        Utc::now().to_rfc3339()
    } else {
        expert.created_at.clone()
    };
    let mcp_json = expert
        .mcp
        .as_ref()
        .and_then(|m| serde_json::to_string(m).ok());
    conn.execute(
        "INSERT INTO experts (id, name, domain, system_prompt, model, permission_mode, mcp_json, repo_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET
            name = excluded.name, domain = excluded.domain,
            system_prompt = excluded.system_prompt, model = excluded.model,
            permission_mode = excluded.permission_mode, mcp_json = excluded.mcp_json,
            repo_id = excluded.repo_id",
        params![
            id,
            expert.name,
            expert.domain,
            expert.system_prompt,
            expert.model,
            expert.permission_mode,
            mcp_json,
            expert.repo_id,
            created_at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(Expert {
        id,
        created_at,
        ..expert
    })
}

#[tauri::command]
pub fn delete_expert(state: tauri::State<'_, Db>, id: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM experts WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    // Leave memory rows; they're harmless and reusable if the expert returns.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;

    #[test]
    fn memory_key_format() {
        assert_eq!(memory_key("liquibase"), "expert:liquibase");
    }

    #[test]
    fn context_includes_prompt_and_memory() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn.execute(
            "INSERT INTO experts (id, name, system_prompt, permission_mode, created_at)
             VALUES ('liquibase', 'Liquibase', 'You manage DB migrations.', 'acceptEdits', '')",
            [],
        )
        .unwrap();
        // Add a memory entry under the expert key.
        conn.execute(
            "INSERT INTO knowledge (id, project_id, kind, title, body, weight, created_at)
             VALUES ('k1', 'expert:liquibase', 'convention', 'changelog', 'one changeset per file', 1.0, '')",
            [],
        )
        .unwrap();

        let ctx = context_for(&conn, None, "liquibase", "how to structure a changelog file").unwrap();
        assert!(ctx.contains("Liquibase"));
        assert!(ctx.contains("manage DB migrations"));
        assert!(ctx.contains("changeset per file"));

        assert!(context_for(&conn, None, "nonexistent", "x").is_none());
    }
}
