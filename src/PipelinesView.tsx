import { useEffect, useState } from "react";
import { api } from "./api";
import { emptyDefinition, type PipelineDefinition, type PipelineSummary } from "./types";
import { PipelineEditor } from "./PipelineEditor";
import { RunConsole } from "./RunConsole";

export function PipelinesView({ onChanged, repoId }: { onChanged?: () => void; repoId?: string }) {
  const [list, setList] = useState<PipelineSummary[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [draft, setDraft] = useState<PipelineDefinition | null>(null);
  const [status, setStatus] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [task, setTask] = useState("");
  const [showTemplate, setShowTemplate] = useState(false);
  const [tplName, setTplName] = useState("Implement an issue");
  const [tplDir, setTplDir] = useState(() => localStorage.getItem("lh_checkout") || "");
  const [tplTest, setTplTest] = useState("");
  const [recipesDir, setRecipesDir] = useState(() => localStorage.getItem("lh_recipes_dir") || "");
  const [recipeMsg, setRecipeMsg] = useState<string | null>(null);

  useEffect(() => {
    if (!recipesDir) api.defaultRecipesDir().then(setRecipesDir).catch(() => {});
  }, []);
  useEffect(() => {
    if (recipesDir) localStorage.setItem("lh_recipes_dir", recipesDir);
  }, [recipesDir]);

  async function exportToFile() {
    if (!selectedId) return;
    try {
      const path = await api.exportPipeline(selectedId, recipesDir || null);
      setRecipeMsg(`Exported → ${path}`);
    } catch (e) {
      setRecipeMsg(String(e));
    }
  }
  async function reloadFromFiles() {
    try {
      const r = await api.importRecipes(recipesDir || null);
      await refresh();
      setRecipeMsg(`Reloaded ${r.imported} recipe(s)${r.errors.length ? ` · ${r.errors.length} error(s)` : ""}`);
    } catch (e) {
      setRecipeMsg(String(e));
    }
  }
  async function scaffoldDocs() {
    try {
      const path = await api.scaffoldRecipes(recipesDir || null, repoId ?? null);
      setRecipeMsg(`Wrote RECIPES.md + example → ${path}. Point your agent here to edit the loop, then Reload.`);
    } catch (e) {
      setRecipeMsg(String(e));
    }
  }

  async function createTemplate() {
    try {
      if (tplDir) localStorage.setItem("lh_checkout", tplDir);
      const p = await api.createIssuePipeline(tplName, tplDir || null, tplTest || null);
      setShowTemplate(false);
      setSelectedId(p.id);
      setDraft(p.definition);
      setStatus(`Created "${p.definition.name}"`);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  }

  async function refresh() {
    setList(await api.listPipelines(repoId ?? null));
    onChanged?.();
  }

  useEffect(() => {
    refresh().catch((e) => setError(String(e)));
  }, []);

  async function open(id: string) {
    try {
      const p = await api.getPipeline(id);
      setSelectedId(p.id);
      setDraft(p.definition);
      setStatus(null);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }

  function create() {
    setSelectedId(null);
    setDraft(emptyDefinition());
    setStatus(null);
    setError(null);
  }

  async function save() {
    if (!draft) return;
    try {
      const saved = selectedId
        ? await api.updatePipeline(selectedId, draft)
        : await api.createPipeline(draft, repoId ?? null);
      setSelectedId(saved.id);
      setDraft(saved.definition);
      setStatus(`Saved "${saved.definition.name}"`);
      setError(null);
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  }

  async function run() {
    if (!selectedId) return;
    try {
      setError(null);
      await api.runPipeline(selectedId, task);
      setStatus("Started — open the Sessions tab to watch it.");
    } catch (e) {
      setError(String(e));
    }
  }

  async function remove() {
    if (!selectedId) return;
    try {
      await api.deletePipeline(selectedId);
      setSelectedId(null);
      setDraft(null);
      setStatus("Deleted");
      await refresh();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="view">
      <aside className="sidebar">
        <div className="toolbar">
          <strong>Loops</strong>
          <span className="spacer" />
          <button onClick={() => setShowTemplate((s) => !s)}>✦ template</button>
          <button onClick={create}>+ new</button>
        </div>
        {showTemplate && (
          <div className="batchform">
            <div className="muted">Implement-an-issue loop (plan → implement → review → wrap)</div>
            <input value={tplName} onChange={(e) => setTplName(e.target.value)} placeholder="name" />
            <input value={tplDir} onChange={(e) => setTplDir(e.target.value)} placeholder="project folder" />
            <input value={tplTest} onChange={(e) => setTplTest(e.target.value)} placeholder="test command (e.g. npm test)" />
            <button onClick={createTemplate}>Create</button>
          </div>
        )}
        <div className="batchform" style={{ borderTop: "1px solid var(--border)" }}>
          <div className="muted">Recipes (files) — a third-party agent edits the YAML; the app loads it</div>
          <input value={recipesDir} onChange={(e) => setRecipesDir(e.target.value)} placeholder="recipes folder" />
          <button onClick={scaffoldDocs}>Write docs + example</button>
          <div className="row">
            <button onClick={exportToFile} disabled={!selectedId}>Export selected</button>
            <button onClick={reloadFromFiles}>Reload from files</button>
          </div>
          {recipeMsg && <p className="muted" style={{ wordBreak: "break-all" }}>{recipeMsg}</p>}
        </div>
        <ul className="plist">
          {list.map((p) => (
            <li
              key={p.id}
              className={p.id === selectedId ? "sel" : ""}
              onClick={() => open(p.id)}
            >
              <span className="pname">{p.name}</span>
              <span className="muted">{p.step_count} steps</span>
            </li>
          ))}
          {list.length === 0 && <li className="muted">No loops yet.</li>}
        </ul>
      </aside>

      <main className="main">
        {draft ? (
          <>
            <div className="toolbar">
              <button className="btn primary" onClick={save}>{selectedId ? "Save" : "Create"}</button>
              {selectedId && (
                <input
                  className="grow"
                  style={{ maxWidth: 320 }}
                  value={task}
                  placeholder="task / issue for {{task}} (optional)"
                  onChange={(e) => setTask(e.target.value)}
                />
              )}
              {selectedId && <button onClick={run}>▶ Run</button>}
              {selectedId && <button onClick={remove}>Delete</button>}
              <span className="spacer" />
              {status && <span className="ok">{status}</span>}
              {error && <span className="err">{error}</span>}
            </div>
            <PipelineEditor definition={draft} onChange={setDraft} />
            {selectedId && <RunConsole />}
          </>
        ) : (
          <div className="placeholder">
            <h1>Loop Harness</h1>
            <p>Select a loop or create a new one.</p>
            {error && <p className="err">{error}</p>}
          </div>
        )}
      </main>
    </div>
  );
}
