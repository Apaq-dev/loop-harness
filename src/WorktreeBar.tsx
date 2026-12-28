import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api } from "./api";
import { Icon } from "./icons";

/** Shows a session's worktree path + branch, with reveal / open-in-editor. */
export function WorktreeBar({ path, branch }: { path?: string | null; branch?: string | null }) {
  if (!path) return null;
  return (
    <div className="wtbar">
      <span className="chip chip-passed wt-branch" title="git branch">
        <Icon name="branch" size={12} /> {branch ?? "—"}
      </span>
      <span className="mono wtpath" title={path}>{path}</span>
      <span className="spacer" />
      <button className="newbtn" onClick={() => revealItemInDir(path).catch(() => {})}>
        <Icon name="folder" size={14} /> Reveal
      </button>
      <button onClick={() => api.openInEditor(path).catch(() => {})}>Open in editor</button>
    </div>
  );
}
