//! Global key/value app settings (SQLite `settings` table). The main one is
//! `repo_path`: the local git repo configured once; every session worktrees off
//! it so the user never picks a folder per session.

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Db;

pub const REPO_PATH: &str = "repo_path";
/// Where per-session worktrees are created. Defaults to `<app-data>/worktrees`. (#3)
pub const WORKTREE_ROOT: &str = "worktree_root";

pub(crate) fn get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        params![key],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|v| !v.trim().is_empty())
}

#[tauri::command]
pub fn get_setting(state: tauri::State<'_, Db>, key: String) -> Result<Option<String>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    Ok(get(&conn, &key))
}

#[tauri::command]
pub fn set_setting(state: tauri::State<'_, Db>, key: String, value: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
