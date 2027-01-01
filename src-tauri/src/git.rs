//! Git helpers (shell-out, cross-platform). Used to capture what a session
//! changed in the working directory. Everything degrades gracefully when the
//! directory isn't a git repo.

use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args);
    // (#25) Don't flash a console window per git call on Windows.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c.output().ok()
}

pub fn is_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"])
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn head_sha(dir: &Path) -> Option<String> {
    let o = git(dir, &["rev-parse", "HEAD"])?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

pub fn current_branch(dir: &Path) -> Option<String> {
    let o = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty())
}

fn untracked(dir: &Path) -> Vec<String> {
    match git(dir, &["ls-files", "--others", "--exclude-standard"]) {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|l| l.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

/// Capture the cumulative changes in `dir` since `base` (a commit sha, or the
/// current HEAD if `None`), including the contents of untracked files rendered
/// as additions. Non-mutating (uses `diff --no-index` for untracked files).
pub fn capture(dir: &Path, base: Option<&str>) -> String {
    let mut out = String::new();

    let base_arg = base.map(|s| s.to_string());
    let mut args = vec!["diff"];
    if let Some(b) = &base_arg {
        args.push(b);
    }
    if let Some(o) = git(dir, &args) {
        out.push_str(&String::from_utf8_lossy(&o.stdout));
    }

    // `--no-index` against the null device renders a whole new file as additions.
    // It exits non-zero when there's a difference, which is expected here. The
    // null path is platform-specific — `/dev/null` doesn't exist on Windows. (M7)
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    for f in untracked(dir) {
        if let Some(o) = git(dir, &["diff", "--no-index", "--", null, &f]) {
            out.push_str(&String::from_utf8_lossy(&o.stdout));
        }
    }

    out
}

/// Best-effort `git fetch` so a `base_ref` like `origin/main` is up to date.
pub fn fetch(repo: &Path) {
    let _ = git(repo, &["fetch", "--quiet"]);
}

/// The remote's default branch ref (`origin/HEAD`) if it resolves, for use as a
/// session's default base. `None` when there's no remote. (#30)
pub fn remote_default_ref(repo: &Path) -> Option<String> {
    let o = git(repo, &["rev-parse", "--verify", "--quiet", "origin/HEAD"])?;
    o.status.success().then(|| "origin/HEAD".to_string())
}

/// Create a new worktree at `path` on a fresh `branch` off `start` (a ref/commit,
/// e.g. `HEAD` or `origin/main`), isolating a session's edits from the main
/// checkout and other concurrent sessions.
pub fn create_worktree(repo: &Path, path: &Path, branch: &str, start: &str) -> Result<(), String> {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(repo)
        .args(["worktree", "add", "-b", branch])
        .arg(path)
        .arg(start);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = c.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Remove a session worktree and delete its branch. Finds the main worktree via
/// `worktree list`, removes the worktree there (`--force`, so uncommitted changes
/// don't block cleanup), then deletes the branch. Best-effort per step. (#2/#3)
pub fn remove_worktree(worktree: &Path) -> Result<(), String> {
    if !is_repo(worktree) {
        return Err("not a git worktree".into());
    }
    let branch = current_branch(worktree);
    // First "worktree <path>" line of `worktree list` is the main working tree.
    let main = git(worktree, &["worktree", "list", "--porcelain"])
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find_map(|l| l.strip_prefix("worktree ").map(|p| p.to_string()))
        })
        .ok_or("could not locate the main worktree")?;
    let main = std::path::PathBuf::from(main);
    let out = {
        let mut c = Command::new("git");
        c.arg("-C").arg(&main).args(["worktree", "remove", "--force"]).arg(worktree);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        c.output().map_err(|e| e.to_string())?
    };
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    // Best-effort branch delete (only our generated loop/ branches).
    if let Some(b) = branch.filter(|b| b.starts_with("loop/")) {
        let _ = git(&main, &["branch", "-D", &b]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(dir: &Path, args: &[&str]) {
        Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    }

    #[test]
    fn captures_tracked_and_untracked_changes() {
        let dir = std::env::temp_dir().join(format!("lh-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q"]);
        run(&dir, &["config", "user.email", "t@t"]);
        run(&dir, &["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        run(&dir, &["add", "-A"]);
        run(&dir, &["commit", "-qm", "init"]);
        let base = head_sha(&dir);

        assert!(is_repo(&dir));
        // Modify a tracked file and add an untracked one.
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "brand new\n").unwrap();

        let diff = capture(&dir, base.as_deref());
        assert!(diff.contains("a.txt"), "tracked change present:\n{diff}");
        assert!(diff.contains("two"), "modified content present");
        assert!(diff.contains("b.txt"), "untracked file present:\n{diff}");
        assert!(diff.contains("brand new"), "untracked content present");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn creates_isolated_worktree() {
        let repo = std::env::temp_dir().join(format!("lh-wt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q"]);
        run(&repo, &["config", "user.email", "t@t"]);
        run(&repo, &["config", "user.name", "t"]);
        std::fs::write(repo.join("a.txt"), "x\n").unwrap();
        run(&repo, &["add", "-A"]);
        run(&repo, &["commit", "-qm", "init"]);

        let wt = std::env::temp_dir().join(format!("lh-wt-out-{}", uuid::Uuid::new_v4()));
        create_worktree(&repo, &wt, "loop/test", "HEAD").unwrap();
        assert!(wt.join("a.txt").exists(), "worktree checked out the repo");
        assert!(is_repo(&wt));

        let _ = std::fs::remove_dir_all(&wt);
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn non_repo_is_detected() {
        let dir = std::env::temp_dir().join(format!("lh-nogit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!is_repo(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
