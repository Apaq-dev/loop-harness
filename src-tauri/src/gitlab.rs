//! GitLab integration: PAT stored in the OS keychain, a small API client, issue
//! intake (feeds the batch launcher), MR status polling, and the MR babysitter.
//!
//! The babysitter reuses the normal run engine: when an MR needs work it runs
//! the chosen pipeline in an isolated worktree with `{{task}}`/`{{mr_branch}}`
//! bound, so the pipeline itself does the checkout / fix / push.

use std::collections::BTreeMap;

use keyring::Entry;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::run;

const SERVICE: &str = "loop-harness";
const USER: &str = "gitlab";

#[derive(Serialize, Deserialize)]
struct Creds {
    host: String,
    token: String,
}

fn entry() -> Result<Entry, String> {
    Entry::new(SERVICE, USER).map_err(|e| e.to_string())
}

fn load_creds() -> Option<Creds> {
    serde_json::from_str(&entry().ok()?.get_password().ok()?).ok()
}

/// Normalize a GitLab host to a scheme + no trailing slash (default gitlab.com).
fn normalize_host(host: &str) -> String {
    let h = host.trim().trim_end_matches('/');
    if h.is_empty() {
        "https://gitlab.com".to_string()
    } else if h.starts_with("http://") || h.starts_with("https://") {
        h.to_string()
    } else {
        format!("https://{h}")
    }
}

/// Percent-encode a project path for the GitLab API (`group/repo` -> `group%2Frepo`).
fn encode_project(project: &str) -> String {
    project.trim().replace('/', "%2F")
}

async fn api_get(path: &str) -> Result<Value, String> {
    let c = load_creds().ok_or("GitLab is not configured")?;
    let url = format!("{}/api/v4/{}", c.host, path);
    let resp = reqwest::Client::new()
        .get(&url)
        .header("PRIVATE-TOKEN", c.token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("GitLab API {} for {}", resp.status(), path));
    }
    resp.json().await.map_err(|e| e.to_string())
}

// ---- Token management ----

#[derive(Serialize)]
pub struct GitlabStatus {
    pub configured: bool,
    pub host: Option<String>,
}

#[tauri::command]
pub fn set_gitlab_token(host: String, token: String) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("Token must not be empty".into());
    }
    let creds = Creds {
        host: normalize_host(&host),
        token: token.trim().to_string(),
    };
    entry()?
        .set_password(&serde_json::to_string(&creds).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clear_gitlab_token() -> Result<(), String> {
    match entry()?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
pub fn gitlab_status() -> GitlabStatus {
    match load_creds() {
        Some(c) => GitlabStatus {
            configured: true,
            host: Some(c.host),
        },
        None => GitlabStatus {
            configured: false,
            host: None,
        },
    }
}

/// Validate the stored token by hitting `/user`; returns the username.
#[tauri::command]
pub async fn test_gitlab() -> Result<String, String> {
    let v = api_get("user").await?;
    Ok(v["username"].as_str().unwrap_or("(unknown)").to_string())
}

// ---- Issue intake ----

#[derive(Serialize)]
pub struct GitlabIssue {
    pub iid: i64,
    pub title: String,
    pub web_url: String,
}

fn parse_issues(v: &Value) -> Vec<GitlabIssue> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|i| {
                    Some(GitlabIssue {
                        iid: i.get("iid")?.as_i64()?,
                        title: i.get("title")?.as_str()?.to_string(),
                        web_url: i.get("web_url").and_then(Value::as_str).unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[tauri::command]
pub async fn list_gitlab_issues(project: String) -> Result<Vec<GitlabIssue>, String> {
    let v = api_get(&format!(
        "projects/{}/issues?state=opened&per_page=50",
        encode_project(&project)
    ))
    .await?;
    Ok(parse_issues(&v))
}

// ---- MR status ----

#[derive(Serialize, Clone)]
pub struct MrStatus {
    pub source_branch: String,
    pub pipeline_status: String,
    pub unresolved_threads: i64,
    pub web_url: String,
}

fn count_unresolved(discussions: &Value) -> i64 {
    discussions
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter(|d| {
                    d.get("notes")
                        .and_then(Value::as_array)
                        .map(|notes| {
                            notes.iter().any(|n| {
                                n.get("resolvable").and_then(Value::as_bool).unwrap_or(false)
                                    && !n.get("resolved").and_then(Value::as_bool).unwrap_or(false)
                            })
                        })
                        .unwrap_or(false)
                })
                .count() as i64
        })
        .unwrap_or(0)
}

fn parse_mr_status(mr: &Value, discussions: &Value) -> MrStatus {
    MrStatus {
        source_branch: mr
            .get("source_branch")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        pipeline_status: mr
            .get("head_pipeline")
            .and_then(|p| p.get("status"))
            .and_then(Value::as_str)
            .unwrap_or("none")
            .to_string(),
        unresolved_threads: count_unresolved(discussions),
        web_url: mr.get("web_url").and_then(Value::as_str).unwrap_or("").to_string(),
    }
}

async fn fetch_mr_status(project: &str, mr_iid: i64) -> Result<MrStatus, String> {
    let pid = encode_project(project);
    let mr = api_get(&format!("projects/{pid}/merge_requests/{mr_iid}")).await?;
    let disc = api_get(&format!(
        "projects/{pid}/merge_requests/{mr_iid}/discussions?per_page=100"
    ))
    .await?;
    Ok(parse_mr_status(&mr, &disc))
}

#[tauri::command]
pub async fn get_mr_status(project: String, mr_iid: i64) -> Result<MrStatus, String> {
    fetch_mr_status(&project, mr_iid).await
}

// ---- MR gate (external gate step: poll until the pipeline resolves) ----

/// GitLab pipeline statuses that won't change on their own (stop polling).
fn is_terminal_pipeline(status: &str) -> bool {
    matches!(
        status,
        "success" | "failed" | "canceled" | "skipped" | "manual" | "none"
    )
}

/// Poll an MR until its head pipeline reaches a terminal state (or `timeout`),
/// streaming progress to the step log. Returns `(passed, summary)`; `summary`
/// is fed back to the agent as `{{gate_output}}` on the next loop iteration.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn poll_mr_gate(
    app: &AppHandle,
    session_id: &str,
    step_run_id: &str,
    project: &str,
    mr_iid: i64,
    poll_secs: u64,
    timeout_secs: u64,
    require_threads_resolved: bool,
    manual_ok: bool,
    cancel: &std::sync::atomic::AtomicBool,
    log_path: &std::path::Path,
) -> Result<(bool, String), String> {
    use std::io::Write;
    use std::sync::atomic::Ordering;

    let logln = |line: String| {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log_path) {
            let _ = writeln!(f, "{line}");
        }
        let _ = app.emit(
            "run:log",
            crate::executor::LogEvent {
                session_id: session_id.to_string(),
                step_run_id: step_run_id.to_string(),
                stream: "agent".into(),
                line,
            },
        );
    };

    let poll_secs = poll_secs.max(5); // GitLab-friendly floor; clamp once + log honestly
    logln(format!(
        "[mr-gate] watching {project} !{mr_iid} (poll {poll_secs}s, timeout {timeout_secs}s)"
    ));
    let start = std::time::Instant::now();
    let mut last: Option<MrStatus> = None;
    loop {
        if cancel.load(Ordering::Relaxed) {
            logln("[mr-gate] cancelled".into());
            return Ok((false, "MR gate cancelled.".into()));
        }
        // (M10) Bound each fetch so a hung GitLab connection can't block the
        // session indefinitely (ignoring both the gate timeout and Stop).
        let status = match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            fetch_mr_status(project, mr_iid),
        )
        .await
        {
            Ok(r) => r?,
            Err(_) => {
                logln("[mr-gate] fetch timed out (30s) — retrying".into());
                if start.elapsed().as_secs() >= timeout_secs {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(poll_secs)).await;
                continue;
            }
        };
        logln(format!(
            "[mr-gate] pipeline={} unresolved_threads={}",
            status.pipeline_status, status.unresolved_threads
        ));
        let terminal = is_terminal_pipeline(&status.pipeline_status);
        last = Some(status);
        if terminal {
            break;
        }
        if start.elapsed().as_secs() >= timeout_secs {
            logln("[mr-gate] timed out waiting for the pipeline".into());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(poll_secs)).await;
    }

    let status = last.ok_or("MR gate: no status fetched")?;
    let ci_ok = status.pipeline_status == "success"
        || (manual_ok && matches!(status.pipeline_status.as_str(), "manual" | "blocked"));
    let passed = ci_ok && (!require_threads_resolved || status.unresolved_threads == 0);
    let summary = format!(
        "GitLab MR !{mr_iid} on '{}': pipeline {}, {} unresolved thread(s). {}",
        status.source_branch,
        status.pipeline_status,
        status.unresolved_threads,
        if passed {
            "Gate PASSED."
        } else {
            "Gate not satisfied — address the CI failures and unresolved review comments, then commit and push to re-trigger CI."
        }
    );
    logln(format!("[mr-gate] -> {}", if passed { "PASS" } else { "FAIL" }));
    Ok((passed, summary))
}

// ---- MR babysitter ----

fn build_babysit_task(mr_iid: i64, status: &MrStatus) -> String {
    format!(
        "GitLab merge request !{mr_iid} on branch '{}' needs work.\n\
         Pipeline status: {}. Unresolved review threads: {}.\n\
         Check out the branch, address the CI failures and review comments, \
         commit, and push so the pipeline re-runs.",
        status.source_branch, status.pipeline_status, status.unresolved_threads
    )
}

/// Watch an MR and run the chosen pipeline whenever it needs work, until the
/// pipeline is green with no unresolved threads (or `max_iterations`). Runs in
/// the background; progress shows up as sessions in the Fleet view.
#[tauri::command]
pub fn babysit_mr(
    app: AppHandle,
    project: String,
    mr_iid: i64,
    pipeline_id: String,
    max_iterations: u32,
    poll_secs: u64,
    require_threads: Option<bool>,
) -> Result<(), String> {
    // Default: require resolved threads. Pass false to let humans keep some
    // threads open on purpose (bot comments, merge-time notices). (#16)
    let require_threads = require_threads.unwrap_or(true);
    tauri::async_runtime::spawn(async move {
        for _ in 0..max_iterations.max(1) {
            let status = match fetch_mr_status(&project, mr_iid).await {
                Ok(s) => s,
                Err(e) => {
                    let _ = app.emit("babysit:log", json!({ "mr_iid": mr_iid, "error": e }));
                    break;
                }
            };
            let _ = app.emit(
                "babysit:log",
                json!({
                    "mr_iid": mr_iid,
                    "pipeline": status.pipeline_status,
                    "unresolved": status.unresolved_threads,
                }),
            );
            if status.pipeline_status == "success"
                && (!require_threads || status.unresolved_threads == 0)
            {
                break; // green (+ threads resolved unless opted out)
            }

            let mut vars = BTreeMap::new();
            vars.insert("task".to_string(), build_babysit_task(mr_iid, &status));
            vars.insert("mr_iid".to_string(), mr_iid.to_string());
            vars.insert("mr_branch".to_string(), status.source_branch.clone());
            // (#15) bind {{project}} so a recipe's gitlab_mr gate resolves it.
            vars.insert("project".to_string(), project.clone());
            let opts = run::RunOpts {
                worktree: true,
                vars,
            };
            let _ = run::run_session(app.clone(), pipeline_id.clone(), opts, None).await;

            // Give CI time to pick up the push before re-checking.
            tokio::time::sleep(std::time::Duration::from_secs(poll_secs.max(10))).await;
        }
        let _ = app.emit("babysit:log", json!({ "mr_iid": mr_iid, "done": true }));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_project_encoding() {
        assert_eq!(normalize_host("gitlab.com"), "https://gitlab.com");
        assert_eq!(normalize_host("https://gl.example.com/"), "https://gl.example.com");
        assert_eq!(normalize_host(""), "https://gitlab.com");
        assert_eq!(encode_project("group/sub/repo"), "group%2Fsub%2Frepo");
    }

    #[test]
    fn parses_issues() {
        let v = json!([
            { "iid": 7, "title": "Fix login", "web_url": "http://x/7" },
            { "iid": 9, "title": "Add pagination", "web_url": "http://x/9" }
        ]);
        let issues = parse_issues(&v);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].iid, 7);
        assert_eq!(issues[1].title, "Add pagination");
    }

    #[test]
    fn parses_mr_status_and_unresolved() {
        let mr = json!({
            "source_branch": "feature/x",
            "web_url": "http://x/mr/1",
            "head_pipeline": { "status": "failed" }
        });
        let disc = json!([
            { "notes": [ { "resolvable": true, "resolved": false } ] },
            { "notes": [ { "resolvable": true, "resolved": true } ] },
            { "notes": [ { "resolvable": false } ] }
        ]);
        let s = parse_mr_status(&mr, &disc);
        assert_eq!(s.source_branch, "feature/x");
        assert_eq!(s.pipeline_status, "failed");
        assert_eq!(s.unresolved_threads, 1);
    }

    #[test]
    fn terminal_pipeline_states() {
        assert!(is_terminal_pipeline("success"));
        assert!(is_terminal_pipeline("failed"));
        assert!(is_terminal_pipeline("none"));
        assert!(!is_terminal_pipeline("running"));
        assert!(!is_terminal_pipeline("pending"));
    }

    #[test]
    fn babysit_task_mentions_context() {
        let s = MrStatus {
            source_branch: "feat/y".into(),
            pipeline_status: "failed".into(),
            unresolved_threads: 2,
            web_url: String::new(),
        };
        let t = build_babysit_task(42, &s);
        assert!(t.contains("!42") && t.contains("feat/y") && t.contains("failed"));
    }
}
