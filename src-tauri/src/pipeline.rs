//! Pipeline persistence + CRUD commands exposed to the frontend.
//!
//! The full `PipelineDefinition` is stored as `definition_json`; `name` is
//! denormalized into its own column so listing is cheap. The connection-level
//! functions (`insert`/`list`/`fetch`/`modify`/`remove`) hold all the logic and
//! are unit-tested directly; the `#[tauri::command]` wrappers just lock state.

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::Serialize;
use uuid::Uuid;

use crate::db::Db;
use crate::model::{Pipeline, PipelineDefinition};

/// Compact row for list views.
#[derive(Serialize)]
pub struct PipelineSummary {
    pub id: String,
    pub name: String,
    pub step_count: usize,
    pub updated_at: String,
    /// The repo this loop belongs to (NULL = unassigned/legacy). (multi-repo 2b)
    pub repo_id: Option<String>,
}

fn parse_definition(json: &str) -> Result<PipelineDefinition, String> {
    serde_json::from_str(json).map_err(|e| e.to_string())
}

pub(crate) fn insert(
    conn: &Connection,
    definition: PipelineDefinition,
    repo_id: Option<&str>,
) -> Result<Pipeline, String> {
    definition.validate()?;
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let json = serde_json::to_string(&definition).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO pipelines (id, name, definition_json, repo_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![id, definition.name, json, repo_id, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(Pipeline {
        id,
        definition,
        created_at: now.clone(),
        updated_at: now,
    })
}

/// The repo a pipeline belongs to, if any.
pub(crate) fn repo_id_of(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row("SELECT repo_id FROM pipelines WHERE id = ?1", params![id], |r| {
        r.get::<_, Option<String>>(0)
    })
    .ok()
    .flatten()
}

/// List pipelines, optionally filtered to one repo. `repo` = `None` → all.
pub(crate) fn list(conn: &Connection, repo: Option<&str>) -> Result<Vec<PipelineSummary>, String> {
    let sql = "SELECT id, name, definition_json, updated_at, repo_id FROM pipelines \
               WHERE (?1 IS NULL OR repo_id = ?1) ORDER BY updated_at DESC";
    let mut stmt = conn.prepare(sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![repo], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in rows {
        let (id, name, json, updated_at, repo_id) = row.map_err(|e| e.to_string())?;
        let step_count = parse_definition(&json).map(|d| d.steps.len()).unwrap_or(0);
        out.push(PipelineSummary {
            id,
            name,
            step_count,
            updated_at,
            repo_id,
        });
    }
    Ok(out)
}

/// Insert, or update in place if a pipeline with the same name exists. Used by
/// file import so re-importing an edited recipe updates the existing one.
pub(crate) fn upsert_by_name(
    conn: &Connection,
    definition: PipelineDefinition,
    repo_id: Option<&str>,
) -> Result<Pipeline, String> {
    use rusqlite::OptionalExtension;
    // Match within the repo, so two repos can have same-named loops. (2b)
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM pipelines WHERE name = ?1 AND repo_id IS ?2",
            params![definition.name, repo_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match existing {
        Some(id) => modify(conn, &id, definition),
        None => insert(conn, definition, repo_id),
    }
}

pub(crate) fn fetch(conn: &Connection, id: &str) -> Result<Pipeline, String> {
    let (id, json, created_at, updated_at) = conn
        .query_row(
            "SELECT id, definition_json, created_at, updated_at FROM pipelines WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => format!("Pipeline '{id}' not found"),
            other => other.to_string(),
        })?;
    Ok(Pipeline {
        id,
        definition: parse_definition(&json)?,
        created_at,
        updated_at,
    })
}

fn modify(conn: &Connection, id: &str, definition: PipelineDefinition) -> Result<Pipeline, String> {
    definition.validate()?;
    let now = Utc::now().to_rfc3339();
    let json = serde_json::to_string(&definition).map_err(|e| e.to_string())?;
    let affected = conn
        .execute(
            "UPDATE pipelines SET name = ?2, definition_json = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, definition.name, json, now],
        )
        .map_err(|e| e.to_string())?;
    if affected == 0 {
        return Err(format!("Pipeline '{id}' not found"));
    }
    let created_at: String = conn
        .query_row(
            "SELECT created_at FROM pipelines WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;
    Ok(Pipeline {
        id: id.to_string(),
        definition,
        created_at,
        updated_at: now,
    })
}

fn remove(conn: &Connection, id: &str) -> Result<(), String> {
    let affected = conn
        .execute("DELETE FROM pipelines WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    if affected == 0 {
        return Err(format!("Pipeline '{id}' not found"));
    }
    Ok(())
}

/// Delete the imported pipeline with this name, if any. Returns whether a row was
/// removed. Used when a recipe file is deleted so the loop doesn't linger. (#26)
pub(crate) fn remove_by_name(conn: &Connection, name: &str) -> Result<bool, String> {
    let affected = conn
        .execute("DELETE FROM pipelines WHERE name = ?1", params![name])
        .map_err(|e| e.to_string())?;
    Ok(affected > 0)
}

// ---- Tauri command wrappers ----

#[tauri::command]
pub fn create_pipeline(
    state: tauri::State<'_, Db>,
    definition: PipelineDefinition,
    repo_id: Option<String>,
) -> Result<Pipeline, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // Fall back to the sole repo when the caller didn't name one.
    let repo = repo_id.or_else(|| crate::repos::sole_repo(&conn));
    insert(&conn, definition, repo.as_deref())
}

#[tauri::command]
pub fn list_pipelines(
    state: tauri::State<'_, Db>,
    repo_id: Option<String>,
) -> Result<Vec<PipelineSummary>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    list(&conn, repo_id.as_deref())
}

#[tauri::command]
pub fn get_pipeline(state: tauri::State<'_, Db>, id: String) -> Result<Pipeline, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    fetch(&conn, &id)
}

#[tauri::command]
pub fn update_pipeline(
    state: tauri::State<'_, Db>,
    id: String,
    definition: PipelineDefinition,
) -> Result<Pipeline, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    modify(&conn, &id, definition)
}

#[tauri::command]
pub fn delete_pipeline(state: tauri::State<'_, Db>, id: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    remove(&conn, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::run_migrations;
    use crate::model::{CommandStep, PipelineDefinition, Step, StepKind, SuccessCriteria};

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        run_migrations(&conn).unwrap();
        conn
    }

    fn sample() -> PipelineDefinition {
        PipelineDefinition {
            name: "test".into(),
            working_dir: Some("/tmp/x".into()),
            base_ref: None,
            env: Default::default(),
            default_model: None,
            roles: vec![],
            steps: vec![Step {
                id: "s1".into(),
                name: "build".into(),
                kind: StepKind::Command(CommandStep {
                    command: "npm run build".into(),
                    shell: Default::default(),
                    cwd: None,
                    env: Default::default(),
                    success: SuccessCriteria::ExitZero,
                }),
            }],
        }
    }

    #[test]
    fn crud_round_trip() {
        let conn = mem();
        let created = insert(&conn, sample(), None).unwrap();
        assert_eq!(list(&conn, None).unwrap().len(), 1);
        assert_eq!(list(&conn, None).unwrap()[0].step_count, 1);

        let fetched = fetch(&conn, &created.id).unwrap();
        assert_eq!(fetched.definition.name, "test");
        assert_eq!(fetched.definition.steps.len(), 1);

        let mut def = fetched.definition.clone();
        def.name = "renamed".into();
        let updated = modify(&conn, &created.id, def).unwrap();
        assert_eq!(updated.definition.name, "renamed");
        assert_eq!(fetch(&conn, &created.id).unwrap().definition.name, "renamed");

        remove(&conn, &created.id).unwrap();
        assert!(list(&conn, None).unwrap().is_empty());
        assert!(fetch(&conn, &created.id).is_err());
    }

    #[test]
    fn rejects_empty_name() {
        let conn = mem();
        let mut def = sample();
        def.name = "   ".into();
        assert!(insert(&conn, def, None).is_err());
    }

    #[test]
    fn same_named_loops_coexist_across_repos() {
        let conn = mem();
        // upsert "test" into two different repos: two rows, not one.
        upsert_by_name(&conn, sample(), Some("repoA")).unwrap();
        upsert_by_name(&conn, sample(), Some("repoB")).unwrap();
        assert_eq!(list(&conn, None).unwrap().len(), 2);
        assert_eq!(list(&conn, Some("repoA")).unwrap().len(), 1);
        assert_eq!(list(&conn, Some("repoB")).unwrap().len(), 1);
        // Re-importing the same repo's recipe updates in place (still 1 there).
        upsert_by_name(&conn, sample(), Some("repoA")).unwrap();
        assert_eq!(list(&conn, Some("repoA")).unwrap().len(), 1);
        assert_eq!(list(&conn, None).unwrap().len(), 2);
    }

    #[test]
    fn validation_recurses_into_parallel() {
        use crate::model::{AgentStep, ParallelStep};
        let mut def = sample();
        // A parallel block whose agent child references a nonexistent role.
        def.steps.push(Step {
            id: "p1".into(),
            name: "experts".into(),
            kind: StepKind::Parallel(ParallelStep {
                steps: vec![Step {
                    id: "a1".into(),
                    name: "coder".into(),
                    kind: StepKind::Agent(AgentStep {
                        role_id: "ghost".into(),
                        prompt: "do".into(),
                        cwd: None,
                        add_dirs: vec![],
                    }),
                }],
            }),
        });
        assert!(def.validate().is_err(), "unknown role inside parallel must fail");
    }

    #[test]
    fn command_step_json_shape() {
        // The TS model expects an internally-tagged `type` discriminator.
        let json = serde_json::to_value(&sample()).unwrap();
        assert_eq!(json["steps"][0]["kind"]["type"], "command");
        assert_eq!(json["steps"][0]["kind"]["success"]["match"], "exit_zero");
    }
}
