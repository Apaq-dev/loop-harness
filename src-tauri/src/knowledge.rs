//! Project knowledge base: curated learnings stored per project, retrieved by
//! keyword relevance and injected into agent prompts so quality compounds over
//! time. Retrieval is keyword/tag scoring (no embeddings, no API spend).

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::Serialize;
use uuid::Uuid;

use crate::db::Db;

#[derive(Serialize, Clone)]
pub struct KnowledgeEntry {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Comma-separated tags.
    pub tags: String,
    pub source_session_id: Option<String>,
    pub weight: f64,
    pub created_at: String,
}

/// Stable project key for knowledge: the pipeline's working dir, or "default".
pub fn project_key(working_dir: Option<&str>) -> String {
    match working_dir {
        Some(d) if !d.trim().is_empty() => d.trim().to_string(),
        _ => "default".to_string(),
    }
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<KnowledgeEntry> {
    Ok(KnowledgeEntry {
        id: r.get(0)?,
        project_id: r.get(1)?,
        kind: r.get(2)?,
        title: r.get(3)?,
        body: r.get(4)?,
        tags: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
        source_session_id: r.get(6)?,
        weight: r.get(7)?,
        created_at: r.get(8)?,
    })
}

const COLS: &str =
    "id, project_id, kind, title, body, tags, source_session_id, weight, created_at";

#[allow(clippy::too_many_arguments)]
fn add(
    conn: &Connection,
    project_id: &str,
    kind: &str,
    title: &str,
    body: &str,
    tags: &str,
    weight: f64,
    source_session_id: Option<&str>,
) -> Result<KnowledgeEntry, String> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO knowledge (id, project_id, kind, title, body, tags, source_session_id, weight, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![id, project_id, kind, title, body, tags, source_session_id, weight, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(KnowledgeEntry {
        id,
        project_id: project_id.to_string(),
        kind: kind.to_string(),
        title: title.to_string(),
        body: body.to_string(),
        tags: tags.to_string(),
        source_session_id: source_session_id.map(str::to_string),
        weight,
        created_at: now,
    })
}

fn list(conn: &Connection, project_id: &str) -> Result<Vec<KnowledgeEntry>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {COLS} FROM knowledge WHERE project_id = ?1 ORDER BY created_at DESC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![project_id], row)
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Very common words that match almost anything and so add noise, not signal.
const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "you", "are", "was", "not", "from", "into",
    "your", "but", "all", "any", "can", "how", "why", "use", "set", "add", "its", "has", "have",
    "will", "when", "then", "than", "out", "per", "via", "should", "must", "does", "whatever",
];

/// Split a query into lowercased terms worth matching on (3+ chars, no stop words).
fn tokenize(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
        .filter(|t| !STOP_WORDS.contains(t))
        .filter(|t| seen.insert(t.to_string()))
        .map(|t| t.to_string())
        .collect()
}

/// Score an entry against query terms. Title/tag hits weigh more than body hits,
/// and the score is normalized by entry size so a long generic entry doesn't
/// outrank a short precise one; `weight` scales the result. (#24)
fn relevance(entry: &KnowledgeEntry, terms: &[String]) -> f64 {
    let title = entry.title.to_lowercase();
    let tags = entry.tags.to_lowercase();
    let body = entry.body.to_lowercase();
    let mut score = 0.0;
    for t in terms {
        if title.contains(t.as_str()) {
            score += 3.0;
        } else if tags.contains(t.as_str()) {
            score += 2.0;
        } else if body.contains(t.as_str()) {
            score += 1.0;
        }
    }
    if score <= 0.0 {
        return 0.0;
    }
    let size = tokenize(&format!("{title} {tags} {body}")).len().max(1) as f64;
    (score / size.sqrt()) * entry.weight.max(0.0)
}

/// Return the most relevant entries for `query` within a project (score > 0).
pub fn retrieve(
    conn: &Connection,
    project_id: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<KnowledgeEntry>, String> {
    let terms = tokenize(query);
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut scored: Vec<(f64, KnowledgeEntry)> = list(conn, project_id)?
        .into_iter()
        .map(|e| (relevance(&e, &terms), e))
        .filter(|(s, _)| *s > 0.0)
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    Ok(scored.into_iter().take(limit).map(|(_, e)| e).collect())
}

/// Format retrieved entries for injection into an agent's system prompt.
pub fn format_for_prompt(entries: &[KnowledgeEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let mut s = String::from(
        "# Project knowledge (learned from past sessions)\nApply these when relevant:\n",
    );
    for e in entries {
        s.push_str(&format!("- [{}] {}: {}\n", e.kind, e.title, e.body));
    }
    Some(s)
}

// ---- Tauri command wrappers ----

#[tauri::command]
pub fn add_knowledge(
    state: tauri::State<'_, Db>,
    project_id: String,
    kind: String,
    title: String,
    body: String,
    tags: String,
    weight: Option<f64>,
) -> Result<KnowledgeEntry, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    add(&conn, &project_id, &kind, &title, &body, &tags, weight.unwrap_or(1.0), None)
}

#[tauri::command]
pub fn list_knowledge(
    state: tauri::State<'_, Db>,
    project_id: String,
) -> Result<Vec<KnowledgeEntry>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    list(&conn, &project_id)
}

#[tauri::command]
pub fn update_knowledge(
    state: tauri::State<'_, Db>,
    id: String,
    kind: String,
    title: String,
    body: String,
    tags: String,
    weight: f64,
) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "UPDATE knowledge SET kind = ?2, title = ?3, body = ?4, tags = ?5, weight = ?6 WHERE id = ?1",
            params![id, kind, title, body, tags, weight],
        )
        .map_err(|e| e.to_string())?;
    if n == 0 {
        return Err(format!("Knowledge '{id}' not found"));
    }
    Ok(())
}

#[tauri::command]
pub fn delete_knowledge(state: tauri::State<'_, Db>, id: String) -> Result<(), String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM knowledge WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Distinct project keys that have knowledge, for the curation UI.
#[tauri::command]
pub fn list_knowledge_projects(state: tauri::State<'_, Db>) -> Result<Vec<String>, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare("SELECT DISTINCT project_id FROM knowledge ORDER BY project_id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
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

    #[test]
    fn tokenize_drops_short_stop_and_dups() {
        // "the" is now a stop word; "is" is too short.
        assert_eq!(tokenize("Fix the Flaky  flaky test!!"), vec!["fix", "flaky", "test"]);
    }

    #[test]
    fn retrieve_ranks_by_relevance() {
        let conn = mem();
        add(&conn, "proj", "convention", "Use pnpm", "Always use pnpm not npm", "build", 1.0, None).unwrap();
        add(&conn, "proj", "pitfall", "Flaky login test", "Login test is timing-sensitive; add waits", "test,login", 1.0, None).unwrap();
        add(&conn, "other", "x", "unrelated", "nothing", "", 1.0, None).unwrap();

        let hits = retrieve(&conn, "proj", "the login test is flaky", 5).unwrap();
        assert_eq!(hits.len(), 1, "only the login pitfall matches, scoped to project");
        assert_eq!(hits[0].title, "Flaky login test");

        // No matching terms -> nothing.
        assert!(retrieve(&conn, "proj", "zzz", 5).unwrap().is_empty());
    }

    #[test]
    fn weight_boosts_ranking() {
        let conn = mem();
        add(&conn, "p", "pref", "deploy notes", "deploy carefully", "deploy", 1.0, None).unwrap();
        add(&conn, "p", "pitfall", "deploy rule", "deploy carefully", "deploy", 5.0, None).unwrap();
        let hits = retrieve(&conn, "p", "deploy", 5).unwrap();
        assert_eq!(hits[0].title, "deploy rule", "higher weight ranks first");
    }

    #[test]
    fn format_injects_entries() {
        let conn = mem();
        let e = add(&conn, "p", "convention", "Use pnpm", "not npm", "", 1.0, None).unwrap();
        let text = format_for_prompt(&[e]).unwrap();
        assert!(text.contains("Project knowledge"));
        assert!(text.contains("[convention] Use pnpm: not npm"));
        assert!(format_for_prompt(&[]).is_none());
    }

    #[test]
    fn project_key_defaults() {
        assert_eq!(project_key(Some("/repo")), "/repo");
        assert_eq!(project_key(None), "default");
        assert_eq!(project_key(Some("  ")), "default");
    }
}
