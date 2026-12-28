import { useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api } from "./api";
import { Icon } from "./icons";

/** Shows a session's worktree path + branch, with reveal / open-in-editor, and
 *  (for a finished session) a button to remove the worktree + branch. (#3) */
export function WorktreeBar({
  path,
  branch,
  sessionId,
}: {
  path?: string | null;
  branch?: string | null;
  sessionId?: string;
}) {
  const [removed, setRemoved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  if (!path) return null;
  if (removed) return <div className="wtbar muted">Worktree removed.</div>;

  async function remove() {
    if (!sessionId) return;
    setBusy(true);
    setErr(null);
    try {
      await api.cleanupWorktree(sessionId);
      setRemoved(true);
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="wtbar">
      <span className="chip chip-passed wt-branch" title="git branch">
        <Icon name="branch" size={12} /> {branch ?? "—"}
      </span>
      <span className="mono wtpath" title={path}>{path}</span>
      <span className="spacer" />
      {err && <span className="err" style={{ fontSize: 11 }}>{err}</span>}
      <button className="newbtn" onClick={() => revealItemInDir(path!).catch(() => {})}>
        <Icon name="folder" size={14} /> Reveal
      </button>
      <button onClick={() => api.openInEditor(path!).catch(() => {})}>Open in editor</button>
      {sessionId && (
        <button className="newbtn" title="remove this worktree + branch" disabled={busy} onClick={remove}>
          <Icon name="alert" size={14} /> {busy ? "Removing…" : "Remove worktree"}
        </button>
      )}
    </div>
  );
}
