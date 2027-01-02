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
    /// Stable surrogate key (memory is stored under `expert:<id>`). Assigned by
    /// the backend; the UI treats it as opaque.
    pub id: String,
    /// The id a recipe role references to inherit this expert (e.g. `coder`),
    /// unique within a repo.
    #[serde(default)]
    pub role_id: String,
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
            &format!("SELECT {COLS} FROM experts WHERE {BY_ROLE}"),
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
        role_id: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
        name: r.get(2)?,
        domain: r.get(3)?,
        system_prompt: r.get(4)?,
        model: r.get(5)?,
        permission_mode: r.get(6)?,
        mcp: r
            .get::<_, Option<String>>(7)?
            .and_then(|s| serde_json::from_str(&s).ok()),
        repo_id: r.get(8)?,
        created_at: r.get(9)?,
    })
}

const COLS: &str = "id, role_id, name, domain, system_prompt, model, permission_mode, mcp_json, repo_id, created_at";

/// Find an expert by the role a recipe references, within a repo. `?1` = role_id,
/// `?2` = repo id (NULL matches legacy repo-less experts).
const BY_ROLE: &str = "role_id = ?1 AND (?2 IS NULL OR repo_id = ?2 OR repo_id IS NULL)";

/// The stable surrogate id of the expert backing `role_id` in `repo_id`, if any.
/// Memory is keyed by this (`expert:<id>`), so callers that only know the role id
/// must resolve it here before reading/writing memory. (docs-H1)
pub(crate) fn surrogate_id(conn: &Connection, repo_id: Option<&str>, role_id: &str) -> Option<String> {
    conn.query_row(
        &format!("SELECT id FROM experts WHERE {BY_ROLE}"),
        params![role_id, repo_id],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

/// Build the injectable context for an agent step whose role matches an expert:
/// the expert's system prompt followed by its most relevant memory.
pub(crate) fn context_for(conn: &Connection, repo_id: Option<&str>, role_id: &str, query: &str) -> Option<String> {
    let expert = conn
        .query_row(
            &format!("SELECT {COLS} FROM experts WHERE {BY_ROLE}"),
            params![role_id, repo_id],
            row,
        )
        .ok()?;
    let mut out = String::new();
    if let Some(sp) = expert.system_prompt.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("# Expert: {}\n{}\n", expert.name, sp));
    }
    // Memory is keyed by the stable surrogate id, not the role name.
    let mem = knowledge::retrieve(conn, &memory_key(&expert.id), query, 6).unwrap_or_default();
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
pub fn list_experts(
    state: tauri::State<'_, Db>,
    repo_id: Option<String>,
) -> Result<Vec<Expert>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // `repo_id = None` → all experts; otherwise just that repo's. (multi-repo)
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLS} FROM experts WHERE (?1 IS NULL OR repo_id = ?1) ORDER BY name"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![repo_id], row).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_expert(state: tauri::State<'_, Db>, expert: Expert) -> Result<Expert, String> {
    if expert.name.trim().is_empty() {
        return Err("Expert name is required".into());
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // The role a recipe references. Fall back to the legacy `id`-as-role-name.
    let role_id = if expert.role_id.trim().is_empty() {
        expert.id.trim().to_string()
    } else {
        expert.role_id.trim().to_string()
    };
    if role_id.is_empty() {
        return Err("A role id is required (the id a recipe role references).".into());
    }
    // Resolve the surrogate id: an explicit existing one, else an expert already
    // under this (repo, role), else a fresh uuid.
    let id = if !expert.id.trim().is_empty() {
        expert.id.trim().to_string()
    } else {
        conn.query_row(
            "SELECT id FROM experts WHERE role_id = ?1 AND repo_id IS ?2",
            params![role_id, expert.repo_id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_else(|_| Uuid::new_v4().to_string())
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
        "INSERT INTO experts (id, role_id, name, domain, system_prompt, model, permission_mode, mcp_json, repo_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
            role_id = excluded.role_id, name = excluded.name, domain = excluded.domain,
            system_prompt = excluded.system_prompt, model = excluded.model,
            permission_mode = excluded.permission_mode, mcp_json = excluded.mcp_json,
            repo_id = excluded.repo_id",
        params![
            id,
            role_id,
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
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            format!("A '{role_id}' expert already exists in this repo.")
        } else {
            e.to_string()
        }
    })?;
    Ok(Expert { id, role_id, created_at, ..expert })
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
            "INSERT INTO experts (id, role_id, name, system_prompt, permission_mode, created_at)
             VALUES ('liquibase', 'liquibase', 'Liquibase', 'You manage DB migrations.', 'acceptEdits', '')",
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

    #[test]
    fn two_repos_each_have_their_own_coder() {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        // Same role id `coder` in two repos, distinct surrogate ids + prompts.
        conn.execute(
            "INSERT INTO experts (id, role_id, name, system_prompt, permission_mode, repo_id, created_at)
             VALUES ('s-web','coder','Web Coder','web persona','acceptEdits','repoWeb',''),
                    ('s-api','coder','Api Coder','api persona','acceptEdits','repoApi','')",
            [],
        )
        .unwrap();

        // Each repo resolves to its own surrogate + persona.
        assert_eq!(surrogate_id(&conn, Some("repoWeb"), "coder").as_deref(), Some("s-web"));
        assert_eq!(surrogate_id(&conn, Some("repoApi"), "coder").as_deref(), Some("s-api"));

        let web = context_for(&conn, Some("repoWeb"), "coder", "persona").unwrap();
        assert!(web.contains("web persona") && !web.contains("api persona"));
        let api = context_for(&conn, Some("repoApi"), "coder", "persona").unwrap();
        assert!(api.contains("api persona") && !api.contains("web persona"));

        // Memory is keyed by the surrogate, so each repo's coder has its own.
        assert_eq!(memory_key("s-web"), "expert:s-web");
    }
}
