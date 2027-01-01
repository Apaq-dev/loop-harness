//! Command execution with live output streaming.
//!
//! `run_command` spawns a shell command, streams each stdout/stderr line to the
//! frontend as a `run:log` event (and to a per-step log file on disk), then
//! evaluates the step's `SuccessCriteria`. It is the reusable primitive the
//! pipeline runner (and later the loop engine, M6) builds on.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;

use crate::model::{CommandStep, ShellKind, SuccessCriteria};

/// A single streamed output line.
#[derive(Clone, Serialize)]
pub struct LogEvent {
    pub session_id: String,
    pub step_run_id: String,
    pub stream: &'static str, // "stdout" | "stderr"
    pub line: String,
}

/// Result of running one command.
pub struct CommandOutcome {
    pub passed: bool,
    pub exit_code: Option<i32>,
    /// Combined stdout+stderr, used for regex success criteria and (in M6) the
    /// loop engine's feedback prompt.
    #[allow(dead_code)]
    pub captured: String,
}

/// Locate a usable `bash`. On Windows, prefer Git Bash over `PATH` — bare `bash`
/// there usually resolves to WSL's bash, a different OS with different tools. (#10)
fn bash_program() -> String {
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Ok(pf) = std::env::var(key) {
                let p = std::path::Path::new(&pf).join("Git").join("bin").join("bash.exe");
                if p.exists() {
                    return p.to_string_lossy().into_owned();
                }
            }
        }
    }
    "bash".to_string()
}

/// Resolve the shell invocation for the current OS / explicit override.
fn shell_invocation(shell: &ShellKind) -> (String, &'static str) {
    match shell {
        ShellKind::Auto => {
            if cfg!(windows) {
                ("cmd".into(), "/C")
            } else {
                ("sh".into(), "-c")
            }
        }
        ShellKind::Sh => ("sh".into(), "-c"),
        ShellKind::Bash => (bash_program(), "-c"),
        ShellKind::Cmd => ("cmd".into(), "/C"),
        ShellKind::PowerShell => ("powershell".into(), "-Command"),
    }
}

fn resolve_cwd(step: &CommandStep, default_cwd: &Path) -> PathBuf {
    match &step.cwd {
        Some(c) if !c.trim().is_empty() => PathBuf::from(c),
        _ => default_cwd.to_path_buf(),
    }
}

fn evaluate(success: &SuccessCriteria, exit_code: Option<i32>, captured: &str) -> bool {
    match success {
        SuccessCriteria::ExitZero => exit_code == Some(0),
        SuccessCriteria::ExitCode { code } => exit_code == Some(*code),
        SuccessCriteria::StdoutMatches { pattern } => Regex::new(pattern)
            .map(|re| re.is_match(captured))
            .unwrap_or(false),
        SuccessCriteria::StdoutNotMatches { pattern } => Regex::new(pattern)
            .map(|re| !re.is_match(captured))
            .unwrap_or(false),
    }
}

/// Spawn the command, stream each line to `on_line`, and mirror output to the
/// log file. Returns `(exit_code, combined_output)`. Kept free of `AppHandle`
/// so it is directly testable; `run_command` wraps it with event emission.
async fn stream_and_capture(
    step: &CommandStep,
    default_cwd: &Path,
    log_path: &Path,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&'static str, &str),
) -> std::io::Result<(Option<i32>, String)> {
    let (program, flag) = shell_invocation(&step.shell);
    let cwd = resolve_cwd(step, default_cwd);

    let mut child = {
        let mut c = TokioCommand::new(&program);
        c.arg(flag).arg(&step.command).current_dir(&cwd);
        for (k, v) in &step.env {
            c.env(k, v);
        }
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        // (#25) Don't pop a console window for each gate on Windows.
        #[cfg(windows)]
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        c.spawn()?
    };

    if let Some(parent) = log_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let mut log_file = tokio::fs::File::create(log_path).await?;

    let mut out = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut captured = String::new();
    let (mut out_done, mut err_done) = (false, false);
    // (#7) Cap the on-disk log so a chatty command (e.g. a full test suite) can't
    // grow it without bound. The live UI already tails; `captured` stays full for
    // success criteria + loop feedback.
    const MAX_LOG_BYTES: usize = 2_000_000;
    let mut log_bytes = 0usize;
    let mut log_capped = false;

    let mut cancelled = false;
    while !(out_done && err_done) {
        let (stream, maybe_line) = tokio::select! {
            // (H5) Poll the cancel flag so Stop interrupts a long gate/command
            // mid-run, not only between steps.
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.start_kill();
                    cancelled = true;
                    break;
                }
                continue;
            }
            r = out.next_line(), if !out_done => ("stdout", r?),
            r = err.next_line(), if !err_done => ("stderr", r?),
        };
        match maybe_line {
            Some(line) => {
                captured.push_str(&line);
                captured.push('\n');
                if !log_capped {
                    if log_bytes > MAX_LOG_BYTES {
                        let _ = log_file.write_all(b"\n[log truncated]\n").await;
                        log_capped = true;
                    } else {
                        let _ = log_file.write_all(line.as_bytes()).await;
                        let _ = log_file.write_all(b"\n").await;
                        log_bytes += line.len() + 1;
                    }
                }
                on_line(stream, &line);
            }
            None => {
                if stream == "stdout" {
                    out_done = true;
                } else {
                    err_done = true;
                }
            }
        }
    }

    let status = child.wait().await?;
    if cancelled {
        let _ = log_file.write_all(b"\n[stopped]\n").await;
        captured.push_str("\n[stopped]\n");
    }
    let _ = log_file.flush().await;
    // A killed process reports no clean exit code — surface a non-zero so the
    // step counts as failed rather than accidentally "passing".
    let code = if cancelled { status.code().or(Some(-1)) } else { status.code() };
    Ok((code, captured))
}

#[allow(clippy::too_many_arguments)]
pub async fn run_command(
    app: &AppHandle,
    session_id: &str,
    step_run_id: &str,
    step: &CommandStep,
    default_cwd: &Path,
    log_path: &Path,
    cancel: &AtomicBool,
) -> std::io::Result<CommandOutcome> {
    let (exit_code, captured) =
        stream_and_capture(step, default_cwd, log_path, cancel, |stream, line| {
            let _ = app.emit(
                "run:log",
                LogEvent {
                    session_id: session_id.to_string(),
                    step_run_id: step_run_id.to_string(),
                    stream,
                    line: line.to_string(),
                },
            );
        })
        .await?;

    let passed = evaluate(&step.success, exit_code, &captured);
    Ok(CommandOutcome {
        passed,
        exit_code,
        captured,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn cmd(command: &str, success: SuccessCriteria) -> CommandStep {
        CommandStep {
            command: command.into(),
            shell: ShellKind::Auto,
            cwd: None,
            env: BTreeMap::new(),
            success,
        }
    }

    #[test]
    fn evaluate_criteria() {
        assert!(evaluate(&SuccessCriteria::ExitZero, Some(0), ""));
        assert!(!evaluate(&SuccessCriteria::ExitZero, Some(1), ""));
        assert!(evaluate(&SuccessCriteria::ExitCode { code: 2 }, Some(2), ""));
        assert!(evaluate(
            &SuccessCriteria::StdoutMatches { pattern: "err".into() },
            Some(0),
            "an error\n"
        ));
        assert!(evaluate(
            &SuccessCriteria::StdoutNotMatches { pattern: "err".into() },
            Some(0),
            "all good\n"
        ));
    }

    #[tokio::test]
    async fn runs_and_captures_output() {
        let dir = std::env::temp_dir().join(format!("lh-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("out.log");

        let mut lines: Vec<String> = Vec::new();
        let (exit, captured) = stream_and_capture(
            &cmd("echo hello && echo oops 1>&2", SuccessCriteria::ExitZero),
            &dir,
            &log,
            &AtomicBool::new(false),
            |_stream, line| lines.push(line.to_string()),
        )
        .await
        .unwrap();

        assert_eq!(exit, Some(0));
        assert!(captured.contains("hello"));
        assert!(captured.contains("oops"));
        assert!(lines.iter().any(|l| l.contains("hello")));
        // Log file mirrors captured output.
        let on_disk = std::fs::read_to_string(&log).unwrap();
        assert!(on_disk.contains("hello"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn nonzero_exit_fails_exit_zero_criteria() {
        let dir = std::env::temp_dir().join(format!("lh-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (exit, _c) = stream_and_capture(
            &cmd("exit 3", SuccessCriteria::ExitZero),
            &dir,
            &dir.join("o.log"),
            &AtomicBool::new(false),
            |_, _| {},
        )
        .await
        .unwrap();
        assert_eq!(exit, Some(3));
        assert!(!evaluate(&SuccessCriteria::ExitZero, exit, ""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
