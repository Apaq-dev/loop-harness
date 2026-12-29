//! Aggregate metrics (#4), computed on demand from `sessions` + `step_runs`.
//! Per-session metrics (#5) are derived client-side from the session detail.

use serde::Serialize;

use crate::db::Db;

#[derive(Serialize)]
pub struct RecipeAgg {
    pub name: String,
    pub sessions: i64,
    pub cost_usd: f64,
}

#[derive(Serialize)]
pub struct DaySpend {
    pub day: String,
    pub cost_usd: f64,
}

#[derive(Serialize)]
pub struct GlobalKpis {
    pub sessions: i64,
    pub completed: i64,
    pub failed: i64,
    pub interrupted: i64,
    pub running: i64,
    pub cost_usd: f64,
    pub tokens: i64,
    /// Fraction of terminal gate runs that passed (0..1), or `None` if no gates ran.
    pub gate_pass_rate: Option<f64>,
    /// Mean wall-clock of terminal sessions, in seconds.
    pub avg_duration_secs: Option<f64>,
    pub by_recipe: Vec<RecipeAgg>,
    /// Spend per day (YYYY-MM-DD), most recent 14 days with spend.
    pub spend_by_day: Vec<DaySpend>,
}

#[tauri::command]
pub fn global_kpis(state: tauri::State<'_, Db>) -> Result<GlobalKpis, String> {
    use std::collections::BTreeMap;
    let conn = state.0.lock().map_err(|e| e.to_string())?;

    let mut k = GlobalKpis {
        sessions: 0,
        completed: 0,
        failed: 0,
        interrupted: 0,
        running: 0,
        cost_usd: 0.0,
        tokens: 0,
        gate_pass_rate: None,
        avg_duration_secs: None,
        by_recipe: Vec::new(),
        spend_by_day: Vec::new(),
    };
    let mut by_recipe: BTreeMap<String, (i64, f64)> = BTreeMap::new();
    let mut by_day: BTreeMap<String, f64> = BTreeMap::new();
    let (mut dur_sum, mut dur_n) = (0f64, 0i64);

    {
        let mut stmt = conn
            .prepare("SELECT status, cost_usd, tokens, started_at, ended_at, pipeline_snapshot_json FROM sessions")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (status, cost, tokens, started, ended, snap) = row.map_err(|e| e.to_string())?;
            k.sessions += 1;
            k.cost_usd += cost;
            k.tokens += tokens;
            match status.as_str() {
                "completed" => k.completed += 1,
                "failed" => k.failed += 1,
                "interrupted" => k.interrupted += 1,
                "running" | "waiting" => k.running += 1,
                _ => {}
            }
            let name = serde_json::from_str::<serde_json::Value>(&snap)
                .ok()
                .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
                .unwrap_or_else(|| "(unknown)".into());
            let e = by_recipe.entry(name).or_insert((0, 0.0));
            e.0 += 1;
            e.1 += cost;
            if cost > 0.0 {
                let day: String = started.chars().take(10).collect();
                *by_day.entry(day).or_insert(0.0) += cost;
            }
            if let Some(end) = ended {
                if let (Ok(s), Ok(e2)) = (
                    chrono::DateTime::parse_from_rfc3339(&started),
                    chrono::DateTime::parse_from_rfc3339(&end),
                ) {
                    let secs = (e2 - s).num_seconds() as f64;
                    if secs >= 0.0 {
                        dur_sum += secs;
                        dur_n += 1;
                    }
                }
            }
        }
    }

    let (passed, total): (i64, i64) = conn
        .query_row(
            "SELECT COALESCE(SUM(status = 'passed'), 0), COUNT(*) FROM step_runs WHERE kind = 'gate'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| e.to_string())?;
    if total > 0 {
        k.gate_pass_rate = Some(passed as f64 / total as f64);
    }
    if dur_n > 0 {
        k.avg_duration_secs = Some(dur_sum / dur_n as f64);
    }

    k.by_recipe = by_recipe
        .into_iter()
        .map(|(name, (sessions, cost_usd))| RecipeAgg { name, sessions, cost_usd })
        .collect();
    k.by_recipe.sort_by(|a, b| b.cost_usd.partial_cmp(&a.cost_usd).unwrap_or(std::cmp::Ordering::Equal));

    let mut days: Vec<DaySpend> = by_day.into_iter().map(|(day, cost_usd)| DaySpend { day, cost_usd }).collect();
    days.sort_by(|a, b| a.day.cmp(&b.day));
    if days.len() > 14 {
        days = days.split_off(days.len() - 14);
    }
    k.spend_by_day = days;

    Ok(k)
}
