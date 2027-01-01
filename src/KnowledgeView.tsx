import { useEffect, useState } from "react";
import { api, type KnowledgeEntry } from "./api";

const KINDS = ["convention", "fix", "pitfall", "pref"] as const;

/**
 * Curate the project knowledge base. Entries are keyed by project (a pipeline's
 * working dir, or "default") and injected into agent prompts at run time.
 */
export function KnowledgeView({ repoPath, repoLabel }: { repoPath?: string; repoLabel?: string } = {}) {
  const [projects, setProjects] = useState<string[]>([]);
  // In a repo workspace the project is locked to the repo's path.
  const [project, setProject] = useState(repoPath ?? "default");
  const [entries, setEntries] = useState<KnowledgeEntry[]>([]);
  const [kind, setKind] = useState<string>("convention");
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [tags, setTags] = useState("");
  const [error, setError] = useState<string | null>(null);

  async function loadProjects() {
    const p = await api.listKnowledgeProjects();
    setProjects(p);
  }
  async function loadEntries(pid: string) {
    try {
      setEntries(await api.listKnowledge(pid));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    if (!repoPath) loadProjects();
  }, [repoPath]);
  useEffect(() => {
    if (repoPath) setProject(repoPath);
  }, [repoPath]);
  useEffect(() => {
    loadEntries(project);
  }, [project]);

  async function add() {
    if (!title.trim()) {
      setError("Title required.");
      return;
    }
    try {
      await api.addKnowledge(project, kind, title.trim(), body.trim(), tags.trim());
      setTitle("");
      setBody("");
      setTags("");
      await loadEntries(project);
      await loadProjects();
    } catch (e) {
      setError(String(e));
    }
  }

  async function remove(id: string) {
    await api.deleteKnowledge(id);
    loadEntries(project);
  }

  return (
    <div className="view">
      <aside className="sidebar">
        <div className="toolbar">
          <strong>Knowledge</strong>
        </div>
        <div className="batchform">
          {!repoPath && (
            <label className="field">
              <span>Project</span>
              <input
                list="kprojects"
                value={project}
                onChange={(e) => setProject(e.target.value)}
              />
              <datalist id="kprojects">
                {projects.map((p) => (
                  <option key={p} value={p} />
                ))}
                <option value="default" />
              </datalist>
            </label>
          )}
          <div className="row">
            <select value={kind} onChange={(e) => setKind(e.target.value)}>
              {KINDS.map((k) => (
                <option key={k} value={k}>{k}</option>
              ))}
            </select>
            <input className="grow" value={title} placeholder="title" onChange={(e) => setTitle(e.target.value)} />
          </div>
          <textarea value={body} placeholder="what to remember…" onChange={(e) => setBody(e.target.value)} />
          <input value={tags} placeholder="tags (comma-separated)" onChange={(e) => setTags(e.target.value)} />
          <button className="btn primary" onClick={add}>+ add entry</button>
          {error && <p className="err">{error}</p>}
        </div>
      </aside>

      <main className="main">
        <div className="toolbar">
          <h1 style={{ margin: 0 }}>{repoLabel ?? project}</h1>
          <span className="muted">{entries.length} entries</span>
        </div>
        <p className="muted">
          The most relevant entries are auto-injected into agent prompts for runs whose
          working dir matches this project.
        </p>
        {entries.map((e) => (
          <div className={`card step step-${e.kind}`} key={e.id}>
            <div className="row">
              <span className="badge">{e.kind}</span>
              <span className="grow"><strong>{e.title}</strong></span>
              {e.tags && <span className="muted">{e.tags}</span>}
              <button onClick={() => remove(e.id)}>✕</button>
            </div>
            {e.body && <div style={{ fontSize: 13 }}>{e.body}</div>}
          </div>
        ))}
        {entries.length === 0 && <p className="muted">No knowledge yet for this project.</p>}
      </main>
    </div>
  );
}
