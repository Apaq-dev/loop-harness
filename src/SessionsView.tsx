import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type SessionDetail, type SessionSummary, type StatusEvent } from "./api";
import { SessionGraph } from "./SessionGraph";
import { WorktreeBar } from "./WorktreeBar";
import type { Step as StepT } from "./types";

const FILTERS = ["all", "running", "completed", "failed", "cancelled", "interrupted"] as const;
type Filter = (typeof FILTERS)[number];

function when(ts: string | null): string {
  return ts ? new Date(ts).toLocaleString() : "—";
}

function duration(start: string, end: string | null): string {
  if (!end) return "";
  const ms = new Date(end).getTime() - new Date(start).getTime();
  if (ms < 1000) return `${ms}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
}

export function SessionsView() {
  const [list, setList] = useState<SessionSummary[]>([]);
  const [filter, setFilter] = useState<Filter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const selectedRef = useRef<string | null>(null);
  selectedRef.current = selectedId;

  async function refresh() {
    try {
      setList(await api.listSessions());
    } catch (e) {
      setError(String(e));
    }
  }

  async function openSession(id: string) {
    setSelectedId(id);
    try {
      setDetail(await api.getSession(id));
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    refresh();
    // Live-refresh as runs progress/finish.
    const un = listen<StatusEvent>("run:status", async (e) => {
      await refresh();
      if (selectedRef.current === e.payload.session_id) {
        api.getSession(e.payload.session_id).then(setDetail).catch(() => {});
      }
    });
    const stepUn = listen("run:step", () => {
      if (selectedRef.current) {
        api.getSession(selectedRef.current).then(setDetail).catch(() => {});
      }
    });
    return () => {
      un.then((f) => f());
      stepUn.then((f) => f());
    };
  }, []);

  const shown = list.filter((s) => filter === "all" || s.status === filter);

  return (
    <div className="view">
      <aside className="sidebar">
        <div className="toolbar">
          <strong>Sessions</strong>
          <span className="spacer" />
          <button onClick={refresh}>↻</button>
        </div>
        <div className="filters">
          {FILTERS.map((f) => (
            <button
              key={f}
              className={`fbtn ${filter === f ? "on" : ""}`}
              onClick={() => setFilter(f)}
            >
              {f}
            </button>
          ))}
        </div>
        <ul className="plist">
          {shown.map((s) => (
            <li
              key={s.id}
              className={s.id === selectedId ? "sel" : ""}
              onClick={() => openSession(s.id)}
            >
              <span className="pname">{s.name}</span>
              <span className={`chip chip-${s.status}`}>{s.status}</span>
              <span className="muted">{when(s.started_at)}</span>
            </li>
          ))}
          {shown.length === 0 && <li className="muted">No sessions.</li>}
        </ul>
      </aside>

      <main className="main">
        {error && <p className="err">{error}</p>}
        {detail ? (
          <SessionDetailView detail={detail} />
        ) : (
          <div className="placeholder">
            <p>Select a session to inspect its steps and logs.</p>
          </div>
        )}
      </main>
    </div>
  );
}

function findStep(steps: StepT[], id: string): StepT | null {
  for (const s of steps) {
    if (s.id === id) return s;
    if (s.kind.type === "loop" || s.kind.type === "parallel") {
      const found = findStep((s.kind as { steps: StepT[] }).steps, id);
      if (found) return found;
    }
  }
  return null;
}

export function SessionDetailView({ detail }: { detail: SessionDetail }) {
  const [selected, setSelected] = useState<string | null>(null);
  const step = selected ? findStep(detail.snapshot.steps, selected) : null;
  const stepRuns = step ? detail.step_runs.filter((r) => r.name === step.name) : [];

  return (
    <div>
      <div className="toolbar">
        <h1 style={{ margin: 0 }}>{detail.name}</h1>
        <span className={`chip chip-${detail.status}`}>{detail.status}</span>
      </div>
      <p className="muted">
        started {when(detail.started_at)} · {detail.ended_at ? `ended ${when(detail.ended_at)}` : "running"}
        {(detail.cost_usd > 0 || detail.tokens > 0) &&
          ` · $${detail.cost_usd.toFixed(4)} · ${detail.tokens.toLocaleString()} tokens`}
      </p>
      <WorktreeBar path={detail.working_dir} branch={detail.branch} />

      <h3>Loop graph <span className="muted" style={{ fontWeight: 400 }}>· drag to arrange · click a step</span></h3>
      <SessionGraph snapshot={detail.snapshot} runs={detail.step_runs} onSelect={setSelected} />

      {step && (
        <div className="stepdetails">
          <div className="toolbar">
            <span className="badge">{step.kind.type}</span>
            <strong className="grow">{step.name}</strong>
            <button className="iconbtn" onClick={() => setSelected(null)}>✕</button>
          </div>
          <StepConfig step={step} />
          {stepRuns.map((r) => (
            <StepRunRow key={r.id} run={r} />
          ))}
          {stepRuns.length === 0 && <p className="muted">Not run yet.</p>}
        </div>
      )}

      {detail.artifacts.length > 0 && (
        <>
          <h3>Changes & artifacts</h3>
          {detail.artifacts.map((a) => (
            <ArtifactRow key={a.id} id={a.id} kind={a.kind} path={a.path} workingDir={detail.working_dir} />
          ))}
        </>
      )}

      <h3>Config snapshot</h3>
      <pre className="snapshot">{JSON.stringify(detail.snapshot, null, 2)}</pre>
    </div>
  );
}

function StepConfig({ step }: { step: StepT }) {
  const k = step.kind;
  if (k.type === "agent")
    return (
      <div className="card">
        <div className="muted">role: {k.role_id}</div>
        <pre className="snapshot">{k.prompt}</pre>
      </div>
    );
  if (k.type === "command") return <pre className="snapshot">{k.command}</pre>;
  if (k.type === "gate")
    return (
      <pre className="snapshot">
        {k.source.source === "gitlab_mr"
          ? `gate: GitLab MR ${k.source.project} !${k.source.mr_iid}`
          : `gate: ${k.source.command}`}
      </pre>
    );
  if (k.type === "wait") return <p className="muted">⏸ {k.message || "checkpoint"}</p>;
  if (k.type === "loop")
    return <p className="muted">loop · max {k.termination?.max_iterations ?? "∞"} iterations · {k.steps.length} steps</p>;
  if (k.type === "parallel") return <p className="muted">parallel · {k.steps.length} steps</p>;
  return null;
}

function ArtifactRow({ id, kind, path, workingDir }: { id: string; kind: string; path: string; workingDir?: string | null }) {
  const [open, setOpen] = useState(false);
  const [content, setContent] = useState<string>("");

  async function toggle() {
    const next = !open;
    setOpen(next);
    if (next && !content) {
      try {
        setContent((await api.readArtifact(id)) || "(empty)");
      } catch (e) {
        setContent(String(e));
      }
    }
  }

  return (
    <div className="card">
      <div className="row" onClick={toggle} style={{ cursor: "pointer" }}>
        <span className="badge">{kind}</span>
        <span className="grow mono" style={{ fontSize: 11 }}>{path.split("/").pop()}</span>
        <span>{open ? "▾" : "▸"}</span>
      </div>
      {open && kind === "diff" ? <DiffView text={content} workingDir={workingDir} /> : open ? <pre className="runlog">{content}</pre> : null}
    </div>
  );
}

type DiffFile = { path: string; adds: number; dels: number; lines: string[] };

/** Split a unified diff into per-file sections with +/- counts. */
function parseDiff(text: string): DiffFile[] {
  const files: DiffFile[] = [];
  let cur: DiffFile | null = null;
  for (const line of text.split("\n")) {
    if (line.startsWith("diff ")) {
      if (cur) files.push(cur);
      const m = line.match(/ b\/(.+)$/);
      cur = { path: m ? m[1] : line.replace(/^diff --git /, ""), adds: 0, dels: 0, lines: [line] };
    } else if (cur) {
      cur.lines.push(line);
      if (line.startsWith("+") && !line.startsWith("+++")) cur.adds++;
      else if (line.startsWith("-") && !line.startsWith("---")) cur.dels++;
    } else if (line.trim()) {
      cur = { path: "(diff)", adds: 0, dels: 0, lines: [line] };
    }
  }
  if (cur) files.push(cur);
  return files;
}

// Files render collapsed; expanding renders only that file's lines, capped so a
// pathological file can't freeze the UI (open the worktree in an editor instead).
const MAX_FILE_LINES = 500;

function DiffView({ text, workingDir }: { text: string; workingDir?: string | null }) {
  const files = useMemo(() => parseDiff(text), [text]);
  const adds = files.reduce((s, f) => s + f.adds, 0);
  const dels = files.reduce((s, f) => s + f.dels, 0);
  return (
    <div className="diffwrap">
      <div className="row" style={{ alignItems: "baseline", gap: 10, padding: "4px 2px" }}>
        <span className="muted">{files.length} file{files.length !== 1 ? "s" : ""} changed</span>
        <span style={{ color: "#3fb950" }}>+{adds}</span>
        <span style={{ color: "#f85149" }}>−{dels}</span>
        <span className="spacer" />
        {workingDir && (
          <button onClick={() => api.openInEditor(workingDir).catch(() => {})}>Open worktree in editor</button>
        )}
      </div>
      {files.map((f, i) => (
        <DiffFileRow key={i} file={f} workingDir={workingDir} />
      ))}
    </div>
  );
}

function DiffFileRow({ file, workingDir }: { file: DiffFile; workingDir?: string | null }) {
  const [open, setOpen] = useState(false);
  const shown = open ? file.lines.slice(0, MAX_FILE_LINES) : [];
  const extra = file.lines.length - MAX_FILE_LINES;
  return (
    <div className="difffile">
      <div className="row" style={{ cursor: "pointer", gap: 8, alignItems: "center" }} onClick={() => setOpen(!open)}>
        <span>{open ? "▾" : "▸"}</span>
        <span className="grow mono" style={{ fontSize: 11 }}>{file.path}</span>
        <span style={{ color: "#3fb950" }}>+{file.adds}</span>
        <span style={{ color: "#f85149" }}>−{file.dels}</span>
        {workingDir && (
          <button
            className="iconbtn"
            title="open file in editor"
            onClick={(e) => {
              e.stopPropagation();
              api.openInEditor(`${workingDir}/${file.path}`).catch(() => {});
            }}
          >
            ↗
          </button>
        )}
      </div>
      {open && (
        <pre className="diff">
          {shown.map((line, i) => {
            let cls = "";
            if (line.startsWith("+") && !line.startsWith("+++")) cls = "add";
            else if (line.startsWith("-") && !line.startsWith("---")) cls = "del";
            else if (line.startsWith("@@")) cls = "hunk";
            else if (line.startsWith("diff ") || line.startsWith("index ")) cls = "meta";
            return (
              <span key={i} className={`dl ${cls}`}>
                {line || " "}
                {"\n"}
              </span>
            );
          })}
          {extra > 0 && (
            <span className="dl meta">… {extra} more lines — open the file in your editor to see the rest{"\n"}</span>
          )}
        </pre>
      )}
    </div>
  );
}

function StepRunRow({ run }: { run: { id: string; name: string; kind: string; status: string; exit_code: number | null; started_at: string; ended_at: string | null; iteration: number } }) {
  const [open, setOpen] = useState(false);
  const [log, setLog] = useState<string>("");

  async function toggle() {
    const next = !open;
    setOpen(next);
    if (next && !log) {
      try {
        const full = (await api.readStepLog(run.id)) || "(no output)";
        // Only render the tail; a multi-MB log would bog the view down.
        const lines = full.split("\n");
        const MAX = 1500;
        setLog(
          lines.length > MAX
            ? `… showing last ${MAX} of ${lines.length} lines …\n` + lines.slice(-MAX).join("\n")
            : full
        );
      } catch (e) {
        setLog(String(e));
      }
    }
  }

  return (
    <div className={`card step step-${run.kind}`}>
      <div className="row" onClick={toggle} style={{ cursor: "pointer" }}>
        <span className="badge">{run.kind}</span>
        <span className="grow">{run.name}</span>
        {run.iteration > 0 && <span className="muted">iter {run.iteration}</span>}
        <span className="muted">{duration(run.started_at, run.ended_at)}</span>
        <span className={`chip chip-${run.status}`}>
          {run.status}
          {run.exit_code != null && run.status === "failed" ? ` (${run.exit_code})` : ""}
        </span>
        <span>{open ? "▾" : "▸"}</span>
      </div>
      {open && <pre className="runlog">{log}</pre>}
    </div>
  );
}
