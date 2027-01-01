import { useEffect, useState } from "react";
import { api, type Expert, type KnowledgeEntry } from "./api";

const PERMISSIONS = ["acceptEdits", "plan", "default", "bypassPermissions"];
const MEM_KINDS = ["convention", "fix", "pitfall", "pref"];

function blankExpert(): Expert {
  return {
    id: "",
    role_id: "",
    name: "",
    domain: "",
    system_prompt: "",
    model: "",
    permission_mode: "acceptEdits",
    created_at: "",
  };
}

/**
 * Manage experts: named roles with a persona + persistent memory. Reference an
 * expert from a recipe by using its id as a step's `role`.
 */
export function ExpertsView({ repoId }: { repoId?: string } = {}) {
  const [list, setList] = useState<Expert[]>([]);
  const [draft, setDraft] = useState<Expert | null>(null);
  const [memory, setMemory] = useState<KnowledgeEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  // new memory entry
  const [mKind, setMKind] = useState("convention");
  const [mTitle, setMTitle] = useState("");
  const [mBody, setMBody] = useState("");

  async function refresh() {
    setList(await api.listExperts(repoId ?? null));
  }
  useEffect(() => {
    refresh().catch((e) => setError(String(e)));
  }, []);

  async function loadMemory(id: string) {
    if (!id) return setMemory([]);
    setMemory(await api.listKnowledge(api.expertMemoryKey(id)));
  }

  function select(e: Expert) {
    setDraft({ ...e });
    loadMemory(e.id);
  }
  function create() {
    setDraft(blankExpert());
    setMemory([]);
  }

  async function save() {
    if (!draft) return;
    try {
      // In a repo workspace, the expert belongs to that repo.
      const saved = await api.saveExpert(repoId ? { ...draft, repo_id: repoId } : draft);
      setDraft(saved);
      await refresh();
      await loadMemory(saved.id);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }
  async function remove() {
    if (!draft?.id) return;
    await api.deleteExpert(draft.id);
    setDraft(null);
    refresh();
  }
  async function addMemory() {
    if (!draft?.id || !mTitle.trim()) return;
    await api.addKnowledge(api.expertMemoryKey(draft.id), mKind, mTitle.trim(), mBody.trim(), "");
    setMTitle("");
    setMBody("");
    loadMemory(draft.id);
  }
  async function delMemory(id: string) {
    await api.deleteKnowledge(id);
    if (draft?.id) loadMemory(draft.id);
  }

  const set = (p: Partial<Expert>) => setDraft((d) => (d ? { ...d, ...p } : d));

  return (
    <div className="view">
      <aside className="sidebar">
        <div className="toolbar">
          <strong>Experts</strong>
          <span className="spacer" />
          <button onClick={create}>+ new</button>
        </div>
        <ul className="plist">
          {list.map((e) => (
            <li key={e.id} className={draft?.id === e.id ? "sel" : ""} onClick={() => select(e)}>
              <span className="pname">{e.name}</span>
              {e.domain && <span className="muted">{e.domain}</span>}
            </li>
          ))}
          {list.length === 0 && <li className="muted">No experts yet.</li>}
        </ul>
      </aside>

      <main className="main">
        {!draft ? (
          <div className="placeholder">
            <h1>Experts</h1>
            <p>Persistent roles with memory — e.g. business-logic, code-style, Liquibase.</p>
            <p className="muted">Reference one from a recipe by using its id as a step's <code>role</code>.</p>
          </div>
        ) : (
          <>
            <div className="toolbar">
              <button className="btn primary" onClick={save}>Save</button>
              {draft.id && <button onClick={remove}>Delete</button>}
              <span className="spacer" />
              {error && <span className="err">{error}</span>}
            </div>

            <div className="row" style={{ maxWidth: 540, gap: 8 }}>
              <label className="field"><span>Role id</span>
                <input
                  className="mono"
                  value={draft.role_id}
                  placeholder="e.g. coder"
                  onChange={(e) => set({ role_id: e.target.value })}
                />
              </label>
              <label className="field grow"><span>Name</span>
                <input value={draft.name} onChange={(e) => set({ name: e.target.value })} />
              </label>
            </div>
            <div className="row" style={{ maxWidth: 540, gap: 8 }}>
              <label className="field grow"><span>Domain</span>
                <input value={draft.domain ?? ""} placeholder="e.g. database migrations" onChange={(e) => set({ domain: e.target.value })} />
              </label>
              <label className="field"><span>Model</span>
                <input value={draft.model ?? ""} placeholder="(default)" onChange={(e) => set({ model: e.target.value })} />
              </label>
              <label className="field"><span>Permission</span>
                <select value={draft.permission_mode} onChange={(e) => set({ permission_mode: e.target.value })}>
                  {PERMISSIONS.map((p) => <option key={p} value={p}>{p}</option>)}
                </select>
              </label>
            </div>
            <label className="field"><span>System prompt (persona)</span>
              <textarea value={draft.system_prompt ?? ""} placeholder="You are the … expert. …" onChange={(e) => set({ system_prompt: e.target.value })} />
            </label>

            <h3>Memory {draft.id ? "" : "(save the expert first)"}</h3>
            {draft.id && (
              <>
                <div className="card">
                  <div className="row">
                    <select value={mKind} onChange={(e) => setMKind(e.target.value)}>
                      {MEM_KINDS.map((k) => <option key={k} value={k}>{k}</option>)}
                    </select>
                    <input className="grow" value={mTitle} placeholder="title" onChange={(e) => setMTitle(e.target.value)} />
                    <button onClick={addMemory}>+ remember</button>
                  </div>
                  <textarea value={mBody} placeholder="what this expert should always keep in mind…" onChange={(e) => setMBody(e.target.value)} />
                </div>
                {memory.map((m) => (
                  <div key={m.id} className={`card step step-${m.kind}`}>
                    <div className="row">
                      <span className="badge">{m.kind}</span>
                      <span className="grow"><strong>{m.title}</strong></span>
                      <button onClick={() => delMemory(m.id)}>✕</button>
                    </div>
                    {m.body && <div style={{ fontSize: 13 }}>{m.body}</div>}
                  </div>
                ))}
                {memory.length === 0 && <p className="muted">No memory yet. It's injected into this expert's loop steps.</p>}
              </>
            )}
          </>
        )}
      </main>
    </div>
  );
}
