//! Registered repositories. A session runs against one repo; loops, knowledge
//! and experts are scoped per repo. There is deliberately no "default" flag —
//! the UI preselects the last-used repo (the `repo_path` setting), and a launch
//! that names no repo is only unambiguous when exactly one repo is registered.
//!
//! Phase 1: the registry + its CRUD + a one-time seed from the old single
//! `repo_path` setting. Launch resolution and per-repo scoping land in later
//! phases; `repo_path` is kept in sync as the "last-used" pointer so existing
//! runs keep working.

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::Serialize;
use uuid::Uuid;

use crate::db::Db;

#[derive(Serialize)]
pub struct Repo {
    pub id: String,
    pub path: String,
    pub label: String,
}

/// Basename of a path, for a default label (e.g. `/src/web-app` -> `web-app`).
fn basename(path: &str) -> String {
    std::path::Path::new(path.trim_end_matches('/'))
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
        .to_string()
}

/// One-time migration: if no repos are registered yet but the old single
/// `repo_path` setting is set, adopt it as the first repo.
pub(crate) fn ensure_seeded(conn: &Connection) -> rusqlite::Result<()> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM repos", [], |r| r.get(0))?;
    if count > 0 {
        return Ok(());
    }
    let existing: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'repo_path'",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .filter(|v| !v.trim().is_empty());
    if let Some(path) = existing {
        conn.execute(
            "INSERT OR IGNORE INTO repos (id, path, label, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![Uuid::new_v4().to_string(), path, basename(&path), Utc::now().to_rfc3339()],
        )?;
    }
    Ok(())
}

/// The registered repo whose path matches `path`, if any (the session's repo).
pub(crate) fn id_for_path(conn: &Connection, path: &str) -> Option<String> {
    conn.query_row("SELECT id FROM repos WHERE path = ?1", params![path], |r| r.get(0))
        .ok()
}

/// A repo's label (for the `recipes/<label>/` subfolder), by id.
pub(crate) fn label_for(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row("SELECT label FROM repos WHERE id = ?1", params![id], |r| r.get(0))
        .ok()
}

/// A repo's base path, by id.
pub(crate) fn path_for(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row("SELECT path FROM repos WHERE id = ?1", params![id], |r| r.get(0))
        .ok()
}

/// All repos as `(id, label)` — for iterating the per-repo recipe subfolders.
pub(crate) fn all_ids_labels(conn: &Connection) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare("SELECT id, label FROM repos ORDER BY added_at ASC") {
        if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
            out = rows.filter_map(Result::ok).collect();
        }
    }
    out
}

/// The single registered repo's id, when exactly one exists.
pub(crate) fn sole_repo(conn: &Connection) -> Option<String> {
    let ids: Vec<String> = {
        let mut stmt = conn.prepare("SELECT id, path FROM repos").ok()?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).ok()?;
        rows.filter_map(Result::ok).collect()
    };
    (ids.len() == 1).then(|| ids[0].clone())
}

/// When exactly one repo is registered (the just-migrated single-repo case),
/// adopt legacy rows into it: experts with no repo, and knowledge stored under
/// the old "default" project key → the repo's path. Idempotent. (multi-repo 2a)
pub(crate) fn backfill(conn: &Connection) -> rusqlite::Result<()> {
    let Some(id) = sole_repo(conn) else { return Ok(()) };
    conn.execute("UPDATE experts SET repo_id = ?1 WHERE repo_id IS NULL", params![id])?;
    conn.execute("UPDATE pipelines SET repo_id = ?1 WHERE repo_id IS NULL", params![id])?;
    if let Ok(path) = conn.query_row("SELECT path FROM repos WHERE id = ?1", params![id], |r| r.get::<_, String>(0)) {
        conn.execute(
            "UPDATE knowledge SET project_id = ?1 WHERE project_id = 'default'",
            params![path],
        )?;
    }
    Ok(())
}

fn list(conn: &Connection) -> Result<Vec<Repo>, String> {
    let mut stmt = conn
        .prepare("SELECT id, path, label FROM repos ORDER BY added_at ASC")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Repo { id: r.get(0)?, path: r.get(1)?, label: r.get(2)? })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Point the legacy `repo_path` setting at `path` (the last-used repo), so the
/// current launch resolution keeps working until a later phase rewires it.
fn set_last_used(conn: &Connection, path: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('repo_path', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![path],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn list_repos(state: tauri::State<'_, Db>) -> Result<Vec<Repo>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    list(&conn)
}

#[tauri::command]
pub fn add_repo(state: tauri::State<'_, Db>, path: String, label: Option<String>) -> Result<Repo, String> {
    let path = path.trim().to_string();
    if path.is_empty() {
        return Err("Path must not be empty".into());
    }
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("Not a folder: {path}"));
    }
    let label = label
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| basename(&path));
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let id = Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO repos (id, path, label, added_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, path, label, Utc::now().to_rfc3339()],
    )
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            "That repository is already registered.".to_string()
        } else {
            e.to_string()
        }
    })?;
    set_last_used(&conn, &path)?;
    Ok(Repo { id, path, label })
}

#[tauri::command]
pub fn rename_repo(state: tauri::State<'_, Db>, id: String, label: String) -> Result<(), String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("Label must not be empty".into());
    }
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute("UPDATE repos SET label = ?2 WHERE id = ?1", params![id, label])
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn remove_repo(state: tauri::State<'_, Db>, id: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let path: Option<String> = conn
        .query_row("SELECT path FROM repos WHERE id = ?1", params![id], |r| r.get(0))
        .ok();
    // (arch-M5) No DB-level FKs, so unlink the repo's rows by hand rather than
    // leaving dangling repo_ids: loops + experts that referenced it become
    // unassigned; past sessions keep their history but lose the (now-gone) repo.
    for t in ["pipelines", "experts", "sessions"] {
        let _ = conn.execute(
            &format!("UPDATE {t} SET repo_id = NULL WHERE repo_id = ?1"),
            params![id],
        );
    }
    conn.execute("DELETE FROM repos WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    // If we removed the last-used repo, point `repo_path` at another (or clear).
    if let Some(removed) = path {
        let cur = crate::settings::get(&conn, "repo_path");
        if cur.as_deref() == Some(removed.as_str()) {
            let next: Option<String> = conn
                .query_row("SELECT path FROM repos ORDER BY added_at ASC LIMIT 1", [], |r| r.get(0))
                .ok();
            set_last_used(&conn, next.as_deref().unwrap_or(""))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;

    fn mem() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        run_migrations(&c).unwrap();
        c
    }
    fn set(c: &Connection, k: &str, v: &str) {
        c.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![k, v],
        )
        .unwrap();
    }
    fn add(c: &Connection, path: &str, label: &str) -> String {
        let id = Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO repos (id, path, label, added_at) VALUES (?1, ?2, ?3, '')",
            params![id, path, label],
        )
        .unwrap();
        id
    }

    #[test]
    fn seed_adopts_old_single_repo_once() {
        let c = mem();
        set(&c, "repo_path", "/src/web-app");
        ensure_seeded(&c).unwrap();
        let repos = list(&c).unwrap();
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].path, "/src/web-app");
        assert_eq!(repos[0].label, "web-app"); // basename
        // Idempotent: a second call doesn't duplicate.
        ensure_seeded(&c).unwrap();
        assert_eq!(list(&c).unwrap().len(), 1);
    }

    #[test]
    fn sole_repo_and_lookups() {
        let c = mem();
        assert!(sole_repo(&c).is_none());
        let id = add(&c, "/src/api", "api");
        assert_eq!(sole_repo(&c).as_deref(), Some(id.as_str()));
        assert_eq!(id_for_path(&c, "/src/api").as_deref(), Some(id.as_str()));
        assert_eq!(path_for(&c, &id).as_deref(), Some("/src/api"));
        assert_eq!(label_for(&c, &id).as_deref(), Some("api"));
        add(&c, "/src/web", "web");
        assert!(sole_repo(&c).is_none()); // two repos → not sole
        assert_eq!(all_ids_labels(&c).len(), 2);
    }

    #[test]
    fn backfill_adopts_legacy_rows_into_sole_repo() {
        let c = mem();
        let id = add(&c, "/src/mono", "mono");
        // A legacy expert + pipeline with no repo, and 'default' knowledge.
        c.execute(
            "INSERT INTO experts (id, role_id, name, permission_mode, created_at)
             VALUES ('e1','coder','Coder','acceptEdits','')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO pipelines (id, name, definition_json, created_at, updated_at)
             VALUES ('p1','loop','{}','','')",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO knowledge (id, project_id, kind, title, body, weight, created_at)
             VALUES ('k1','default','pref','t','b',1.0,'')",
            [],
        )
        .unwrap();

        backfill(&c).unwrap();

        let e_repo: Option<String> = c.query_row("SELECT repo_id FROM experts WHERE id='e1'", [], |r| r.get(0)).unwrap();
        let p_repo: Option<String> = c.query_row("SELECT repo_id FROM pipelines WHERE id='p1'", [], |r| r.get(0)).unwrap();
        let k_proj: String = c.query_row("SELECT project_id FROM knowledge WHERE id='k1'", [], |r| r.get(0)).unwrap();
        assert_eq!(e_repo.as_deref(), Some(id.as_str()));
        assert_eq!(p_repo.as_deref(), Some(id.as_str()));
        assert_eq!(k_proj, "/src/mono"); // 'default' repointed to the repo path

        // With two repos, backfill is a no-op (can't disambiguate).
        add(&c, "/src/other", "other");
        c.execute("INSERT INTO experts (id, role_id, name, permission_mode, created_at) VALUES ('e2','r','N','acceptEdits','')", []).unwrap();
        backfill(&c).unwrap();
        let e2_repo: Option<String> = c.query_row("SELECT repo_id FROM experts WHERE id='e2'", [], |r| r.get(0)).unwrap();
        assert!(e2_repo.is_none());
    }
}
