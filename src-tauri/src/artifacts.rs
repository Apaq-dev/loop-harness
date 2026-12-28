//! Step artifacts (#29): files a step drops in `<worktree>/.loop/artifacts/` are
//! copied into the session store and shown as typed tabs in the session detail.
//! Rendering is chosen by `kind`; untrusted HTML/SVG is sandboxed by the UI.

use std::path::Path;

use rusqlite::Connection;

use crate::session;

/// How the UI should render an artifact, inferred from its file name.
pub fn kind_from_path(path: &Path) -> &'static str {
    let name = path
        .file_name()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    // A `*.chart.json` is a declarative chart spec rendered by the built-in
    // (dependency-free) SVG renderer — checked before the plain-json case.
    if name.ends_with(".chart.json") {
        return "chart";
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "html",
        "md" | "markdown" => "markdown",
        "svg" => "svg",
        "png" | "jpg" | "jpeg" | "gif" | "webp" => "image",
        "json" => "json",
        _ => "text",
    }
}

/// Artifacts larger than this are skipped (keeps the DB/UI responsive).
const MAX_ARTIFACT_BYTES: u64 = 5_000_000;

/// Scan `<worktree>/.loop/artifacts/` and register each file against the session,
/// copying it into `<sessions_dir>/artifacts/` (one row per relative path, latest
/// wins). Best-effort — never fails a run.
pub(crate) fn capture(
    conn: &Connection,
    session_id: &str,
    step_run_id: &str,
    worktree: &Path,
    sessions_dir: &Path,
) {
    let src_root = worktree.join(".loop").join("artifacts");
    if !src_root.is_dir() {
        return;
    }
    let dst_root = sessions_dir.join("artifacts");
    let _ = std::fs::create_dir_all(&dst_root);

    let mut stack = vec![src_root.clone()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            // Skip `.meta` sidecars and anything too big to show.
            if p.extension().and_then(|e| e.to_str()) == Some("meta") {
                continue;
            }
            if std::fs::metadata(&p).map(|m| m.len() > MAX_ARTIFACT_BYTES).unwrap_or(true) {
                continue;
            }
            let rel = match p.strip_prefix(&src_root) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            let dst = dst_root.join(rel);
            if let Some(parent) = dst.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if std::fs::copy(&p, &dst).is_err() {
                continue;
            }
            let meta = serde_json::json!({ "title": rel_str, "rel": rel_str }).to_string();
            let _ = session::upsert_artifact(
                conn,
                session_id,
                Some(step_run_id),
                kind_from_path(&p),
                &dst.to_string_lossy(),
                Some(&meta),
            );
        }
    }
}

/// Standard padded base64 (no deps) for returning image bytes to the UI.
pub fn b64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(T[(b0 >> 2) as usize] as char);
        out.push(T[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 { T[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(b2 & 0x3f) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn kinds() {
        assert_eq!(kind_from_path(Path::new("a/report.html")), "html");
        assert_eq!(kind_from_path(Path::new("x.md")), "markdown");
        assert_eq!(kind_from_path(Path::new("chart.svg")), "svg");
        assert_eq!(kind_from_path(Path::new("p.PNG")), "image");
        assert_eq!(kind_from_path(Path::new("d.json")), "json");
        assert_eq!(kind_from_path(Path::new("metrics.chart.json")), "chart");
        assert_eq!(kind_from_path(Path::new("notes")), "text");
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"f"), "Zg==");
        assert_eq!(b64(b"fo"), "Zm8=");
        assert_eq!(b64(b"foo"), "Zm9v");
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
    }
}
