//! SQLite persistence: connection state, schema migrations, and health checks.
//!
//! The database lives at `<app_data_dir>/loop-harness.db`. Large payloads
//! (step logs, git diffs, artifacts) are stored on disk under
//! `<app_data_dir>/sessions/<session_id>/...`; the DB only keeps paths + short
//! tails so everything survives a reboot.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::Connection;
use serde::Serialize;

/// Tauri-managed handle around the single SQLite connection.
pub struct Db(pub Mutex<Connection>);

/// Ordered list of migrations. The index + 1 is the `user_version` written
/// after each migration runs, so adding a new entry at the end is all it takes
/// to evolve the schema.
const MIGRATIONS: &[&str] = &[
    // v1 — core schema
    r#"
    CREATE TABLE pipelines (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL,
        definition_json TEXT NOT NULL,
        created_at      TEXT NOT NULL,
        updated_at      TEXT NOT NULL
    );

    CREATE TABLE sessions (
        id                     TEXT PRIMARY KEY,
        pipeline_id            TEXT,
        pipeline_snapshot_json TEXT NOT NULL,
        status                 TEXT NOT NULL,
        current_step           INTEGER,
        working_dir            TEXT,
        agent_session_id       TEXT,
        started_at             TEXT NOT NULL,
        ended_at               TEXT,
        FOREIGN KEY (pipeline_id) REFERENCES pipelines (id) ON DELETE SET NULL
    );
    CREATE INDEX idx_sessions_pipeline ON sessions (pipeline_id);
    CREATE INDEX idx_sessions_status ON sessions (status);

    CREATE TABLE step_runs (
        id          TEXT PRIMARY KEY,
        session_id  TEXT NOT NULL,
        step_index  INTEGER NOT NULL,
        iteration   INTEGER NOT NULL DEFAULT 0,
        name        TEXT NOT NULL,
        kind        TEXT NOT NULL,
        status      TEXT NOT NULL,
        exit_code   INTEGER,
        log_path    TEXT,
        started_at  TEXT NOT NULL,
        ended_at    TEXT,
        FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE
    );
    CREATE INDEX idx_step_runs_session ON step_runs (session_id);

    CREATE TABLE artifacts (
        id          TEXT PRIMARY KEY,
        session_id  TEXT NOT NULL,
        step_run_id TEXT,
        kind        TEXT NOT NULL,
        path        TEXT NOT NULL,
        meta_json   TEXT,
        FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE,
        FOREIGN KEY (step_run_id) REFERENCES step_runs (id) ON DELETE CASCADE
    );
    CREATE INDEX idx_artifacts_session ON artifacts (session_id);

    CREATE TABLE knowledge (
        id                TEXT PRIMARY KEY,
        project_id        TEXT NOT NULL,
        kind              TEXT NOT NULL,
        title             TEXT NOT NULL,
        body              TEXT NOT NULL,
        tags              TEXT,
        source_session_id TEXT,
        weight            REAL NOT NULL DEFAULT 1.0,
        created_at        TEXT NOT NULL
    );
    CREATE INDEX idx_knowledge_project ON knowledge (project_id);
    "#,
    // v2 — interactive chat sessions
    r#"
    ALTER TABLE sessions ADD COLUMN kind TEXT NOT NULL DEFAULT 'pipeline';

    CREATE TABLE chat_messages (
        id         TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        role       TEXT NOT NULL,   -- user | assistant | tool | result | error
        content    TEXT NOT NULL,
        meta_json  TEXT,
        created_at TEXT NOT NULL,
        FOREIGN KEY (session_id) REFERENCES sessions (id) ON DELETE CASCADE
    );
    CREATE INDEX idx_chat_messages_session ON chat_messages (session_id);
    "#,
    // v3 — experts (persistent roles with memory). Their memory lives in the
    // knowledge table under project_id = "expert:<id>".
    r#"
    CREATE TABLE experts (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL,
        domain          TEXT,
        system_prompt   TEXT,
        model           TEXT,
        permission_mode TEXT NOT NULL DEFAULT 'acceptEdits',
        created_at      TEXT NOT NULL
    );
    "#,
    // v4 — global key/value app settings (e.g. the local repo path).
    r#"
    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // v5 — the companion (single creature you raise). Derived combat values are
    // computed from the primary stats; Scraps currency is derived (earned - spent).
    r#"
    CREATE TABLE companion (
        id         TEXT PRIMARY KEY,
        name       TEXT NOT NULL,
        seed       INTEGER NOT NULL,
        archetype  TEXT NOT NULL DEFAULT 'Unformed',
        might      INTEGER NOT NULL DEFAULT 5,
        finesse    INTEGER NOT NULL DEFAULT 5,
        arcana     INTEGER NOT NULL DEFAULT 5,
        vigor      INTEGER NOT NULL DEFAULT 5,
        created_at TEXT NOT NULL
    );
    "#,
    // v6 — permanently grown body parts (limbs/organs) that bias primaries and
    // reshape the sprite. part_id references the in-code catalog.
    r#"
    CREATE TABLE companion_parts (
        id           TEXT PRIMARY KEY,
        companion_id TEXT NOT NULL,
        part_id      TEXT NOT NULL,
        created_at   TEXT NOT NULL
    );
    CREATE INDEX idx_companion_parts ON companion_parts (companion_id);
    "#,
    // v7 — re-theme stats to the coding bestiary and drop the limb system.
    r#"
    ALTER TABLE companion RENAME COLUMN might TO throughput;
    ALTER TABLE companion RENAME COLUMN finesse TO precision;
    ALTER TABLE companion RENAME COLUMN arcana TO insight;
    ALTER TABLE companion RENAME COLUMN vigor TO resilience;
    DROP TABLE IF EXISTS companion_parts;
    "#,
    // v8 — persist agent spend (cost/tokens) per step + rolled up per session,
    // and the run variables so an interrupted session can be resumed.
    r#"
    ALTER TABLE sessions  ADD COLUMN cost_usd     REAL    NOT NULL DEFAULT 0;
    ALTER TABLE sessions  ADD COLUMN tokens       INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions  ADD COLUMN run_vars_json TEXT;
    ALTER TABLE step_runs ADD COLUMN cost_usd     REAL    NOT NULL DEFAULT 0;
    ALTER TABLE step_runs ADD COLUMN tokens       INTEGER NOT NULL DEFAULT 0;
    "#,
    // v9 — fine-grained resume: a per-session checkpoint of the in-progress
    // loop (iteration, per-child agent session ids, budget, last gate output)
    // so a resumed run continues mid-loop and `--resume`s the agent threads.
    r#"
    ALTER TABLE sessions ADD COLUMN resume_state_json TEXT;
    "#,
    // v10: experts can declare default MCP servers (JSON array of names). (#28)
    r#"
    ALTER TABLE experts ADD COLUMN mcp_json TEXT;
    "#,
    // v11: record the snapshot step's id on each run so the graph colours nodes
    // by id, not by name (which repeats across phases). (#34)
    r#"
    ALTER TABLE step_runs ADD COLUMN step_id TEXT;
    "#,
    // v12: a per-session title (rename or run-set via .loop/title.txt). (#33)
    r#"
    ALTER TABLE sessions ADD COLUMN title TEXT;
    "#,
    // v13: keep what the developer typed at a `wait` checkpoint (plus whether it
    // was Approve or Request changes), as JSON `{approved,text}`, so later steps
    // and the facts file can see the checkpoint history. (#31)
    r#"
    ALTER TABLE step_runs ADD COLUMN note TEXT;
    "#,
    // v14: registered repositories. Sessions run against one of these; loops,
    // knowledge and experts are scoped per repo. (multi-repo phase 1)
    r#"
    CREATE TABLE repos (
        id        TEXT PRIMARY KEY,
        path      TEXT NOT NULL UNIQUE,
        label     TEXT NOT NULL,
        added_at  TEXT NOT NULL
    );
    "#,
    // v15: scope sessions + experts to a repo. NULL = unassigned/legacy; a
    // startup backfill adopts them into the single seeded repo. (multi-repo 2a)
    r#"
    ALTER TABLE sessions ADD COLUMN repo_id TEXT;
    ALTER TABLE experts  ADD COLUMN repo_id TEXT;
    "#,
    // v16: experts get a stable surrogate `id` (PK, already present) + a separate
    // `role_id` (the name recipe roles match on), unique per repo. Backfill
    // role_id from the old id (which was the role name), so `memory_key(id)` —
    // and thus existing expert memory — is unchanged. Lets two repos each define
    // a `coder`. (multi-repo: composite expert identity)
    r#"
    ALTER TABLE experts ADD COLUMN role_id TEXT;
    UPDATE experts SET role_id = id WHERE role_id IS NULL;
    CREATE UNIQUE INDEX idx_experts_repo_role ON experts (repo_id, role_id);
    "#,
    // v17: loops (recipes) are scoped per repo too — the recipe files live in
    // `recipes/<repo>/` subfolders and each pipeline carries its repo. Backfilled
    // into the single seeded repo at startup. (multi-repo 2b)
    r#"
    ALTER TABLE pipelines ADD COLUMN repo_id TEXT;
    "#,
];

/// Open the database, enable foreign keys, and apply any pending migrations.
pub fn init(app_data_dir: &Path) -> anyhow::Result<Connection> {
    std::fs::create_dir_all(app_data_dir)?;
    let db_path = app_data_dir.join("loop-harness.db");
    // Safety net for updates: if an existing DB is about to be migrated to a
    // newer schema, snapshot it first so a bad migration (or an accidental
    // downgrade) can never lose a user's sessions, loops, or settings.
    // Best-effort — never block launch on it.
    if let Err(e) = backup_before_upgrade(&db_path) {
        eprintln!("[db] pre-upgrade backup skipped: {e}");
    }
    let conn = Connection::open(db_path)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    run_migrations(&conn)?;
    Ok(conn)
}

/// Copy `loop-harness.db` into `backups/` when its schema version is behind the
/// code (i.e. a migration is about to run). No-op for a fresh DB or one already
/// at the current version. Keeps the most recent few snapshots.
fn backup_before_upgrade(db_path: &Path) -> anyhow::Result<()> {
    if !db_path.exists() {
        return Ok(()); // fresh install — nothing to protect yet
    }
    let target = MIGRATIONS.len() as i64;
    let version: i64 = {
        let probe = Connection::open(db_path)?;
        let v = probe.pragma_query_value(None, "user_version", |r| r.get(0))?;
        // Fold any WAL frames into the main file so the plain copy is complete.
        let _ = probe.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        v
    };
    if version <= 0 || version >= target {
        return Ok(()); // not an upgrade (fresh, or already current)
    }
    let dir = db_path
        .parent()
        .map(|p| p.join("backups"))
        .ok_or_else(|| anyhow::anyhow!("no parent dir"))?;
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    std::fs::copy(db_path, dir.join(format!("loop-harness.v{version}.{stamp}.db")))?;
    prune_backups(&dir, 5);
    Ok(())
}

/// Keep only the newest `keep` `*.db` snapshots in `dir`.
fn prune_backups(dir: &Path, keep: usize) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "db"))
        .collect();
    files.sort(); // timestamped names sort chronologically
    if files.len() > keep {
        for old in &files[..files.len() - keep] {
            let _ = std::fs::remove_file(old);
        }
    }
}

pub(crate) fn run_migrations(conn: &Connection) -> anyhow::Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let target = (i + 1) as i64;
        if version < target {
            conn.execute_batch(sql)?;
            conn.pragma_update(None, "user_version", target)?;
        }
    }
    Ok(())
}

/// Snapshot of schema version + row counts, used for the M1 health check and
/// by the UI to confirm the DB is wired up.
#[derive(Serialize)]
pub struct DbHealth {
    pub schema_version: i64,
    pub pipelines: i64,
    pub sessions: i64,
    pub step_runs: i64,
    pub artifacts: i64,
    pub knowledge: i64,
}

#[tauri::command]
pub fn db_health(state: tauri::State<'_, Db>) -> Result<DbHealth, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let count = |t: &str| -> Result<i64, String> {
        conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .map_err(|e| e.to_string())
    };
    Ok(DbHealth {
        schema_version: conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|e| e.to_string())?,
        pipelines: count("pipelines")?,
        sessions: count("sessions")?,
        step_runs: count("step_runs")?,
        artifacts: count("artifacts")?,
        knowledge: count("knowledge")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_up_only_when_upgrading() {
        let dir = std::env::temp_dir().join(format!("lh-dbtest-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let backups = dir.join("backups");

        // An OLD db (schema behind the code) gets snapshotted before migrating.
        let old = dir.join("loop-harness.db");
        Connection::open(&old).unwrap().pragma_update(None, "user_version", 1).unwrap();
        backup_before_upgrade(&old).unwrap();
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);

        // A db already at the current version is NOT snapshotted again.
        let current = dir.join("current.db");
        Connection::open(&current)
            .unwrap()
            .pragma_update(None, "user_version", MIGRATIONS.len() as i64)
            .unwrap();
        backup_before_upgrade(&current).unwrap();
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
