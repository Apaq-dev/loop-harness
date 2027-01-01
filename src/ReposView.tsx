import { useEffect, useState } from "react";
import { api, type Repo } from "./api";
import { PipelinesView } from "./PipelinesView";
import { KnowledgeView } from "./KnowledgeView";
import { ExpertsView } from "./ExpertsView";

type Tab = "loops" | "knowledge" | "experts";
const TABS: Tab[] = ["loops", "knowledge", "experts"];

/**
 * Option D: the per-repo workspace. The top-level Sessions view spans all repos;
 * here you pick a repo and manage its loops, knowledge and experts in one place.
 */
export function ReposView({ onChanged }: { onChanged?: () => void }) {
  const [repos, setRepos] = useState<Repo[]>([]);
  const [sel, setSel] = useState<Repo | null>(null);
  const [tab, setTab] = useState<Tab>("loops");

  useEffect(() => {
    api.listRepos().then(setRepos).catch(() => {});
  }, []);

  if (!sel) {
    return (
      <div className="main">
        <div className="toolbar">
          <h1 style={{ margin: 0 }}>Repos</h1>
          <span className="muted">{repos.length}</span>
        </div>
        <p className="muted" style={{ maxWidth: 560 }}>
          Each repo has its own loops, knowledge and experts. Runs across every repo live
          in <strong>Sessions</strong>. Register repos in <strong>Settings</strong>.
        </p>
        <div className="sgrid">
          {repos.map((r) => (
            <div key={r.id} className="scard" onClick={() => { setSel(r); setTab("loops"); }}>
              <div className="scard-title">{r.label}</div>
              <div className="scard-meta muted mono" style={{ fontSize: 11 }}>{r.path}</div>
            </div>
          ))}
          {repos.length === 0 && (
            <div className="placeholder">No repositories — add one in <strong>Settings</strong>.</div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="shome" style={{ display: "flex", flexDirection: "column", height: "100%" }}>
      <div className="toolbar">
        <button className="iconbtn" onClick={() => setSel(null)}>← Repos</button>
        <h1 style={{ margin: 0 }}>{sel.label}</h1>
        <span className="muted mono" style={{ fontSize: 11 }}>{sel.path}</span>
      </div>
      <div className="dtabs">
        {TABS.map((t) => (
          <button key={t} className={`dtab ${tab === t ? "on" : ""}`} onClick={() => setTab(t)}>
            {t[0].toUpperCase() + t.slice(1)}
          </button>
        ))}
      </div>
      <div style={{ flex: 1, minHeight: 0, overflow: "hidden" }}>
        {/* Remount per repo+tab so each scoped view reloads cleanly. */}
        {tab === "loops" && <PipelinesView key={`l-${sel.id}`} repoId={sel.id} onChanged={onChanged} />}
        {tab === "knowledge" && <KnowledgeView key={`k-${sel.id}`} repoPath={sel.path} repoLabel={sel.label} />}
        {tab === "experts" && <ExpertsView key={`e-${sel.id}`} repoId={sel.id} />}
      </div>
    </div>
  );
}
