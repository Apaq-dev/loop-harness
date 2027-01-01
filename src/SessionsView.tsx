import { useEffect, useMemo, useState } from "react";
import { api, type ArtifactRecord, type SessionDetail } from "./api";
import { SessionGraph } from "./SessionGraph";
import { WorktreeBar } from "./WorktreeBar";
import { classifyLogLine, LOG_KIND_CLASS } from "./logfmt";
import type { Step as StepT, PipelineDefinition, Termination } from "./types";

function when(ts: string | null): string {
  return ts ? new Date(ts).toLocaleString() : "—";
}

function duration(start: string, end: string | null): string {
  if (!end) return "";
  const ms = new Date(end).getTime() - new Date(start).getTime();
  if (ms < 1000) return `${ms}ms`;
  return `${(ms / 1000).toFixed(1)}s`;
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

export type DetailTab = "steps" | "changes" | "artifacts" | "metrics" | "config";

export function SessionDetailView({ detail, onChanged, tab: tabProp, onTab }: { detail: SessionDetail; onChanged?: () => void; tab?: DetailTab; onTab?: (t: DetailTab) => void }) {
  const [selected, setSelected] = useState<string | null>(null);
  const [pruneMsg, setPruneMsg] = useState<string | null>(null);
  const [tabState, setTabState] = useState<DetailTab>("steps");
  const tab = tabProp ?? tabState;
  const setTab = onTab ?? setTabState;
  const step = selected ? findStep(detail.snapshot.steps, selected) : null;
  const stepRuns = step ? detail.step_runs.filter((r) => r.name === step.name) : [];
  const terminal = detail.status !== "running" && detail.status !== "waiting";

  const diffs = detail.artifacts.filter((a) => a.kind === "diff");
  const otherArtifacts = detail.artifacts.filter((a) => a.kind !== "diff");
  const tabs: { key: DetailTab; label: string; count?: number }[] = [
    { key: "steps", label: "Steps" },
    { key: "changes", label: "Changes", count: diffs.length || undefined },
    { key: "artifacts", label: "Artifacts", count: otherArtifacts.length || undefined },
    { key: "metrics", label: "Metrics" },
    { key: "config", label: "Config" },
  ];

  async function prune() {
    setPruneMsg(null);
    try {
      const n = await api.pruneSession(detail.id);
      setPruneMsg(`pruned ${n} step log${n === 1 ? "" : "s"}`);
      onChanged?.();
    } catch (e) {
      setPruneMsg(String(e));
    }
  }

  return (
    <div>
      <div className="toolbar">
        <h1 style={{ margin: 0 }}>{detail.name}</h1>
        <span className={`chip chip-${detail.status}`}>{detail.status}</span>
        <span className="spacer" />
        {pruneMsg && <span className="muted" style={{ fontSize: 11 }}>{pruneMsg}</span>}
        {terminal && (
          <button className="newbtn" title="delete intermediate-iteration step logs, keep the final result" onClick={prune}>
            Prune logs
          </button>
        )}
      </div>
      <p className="muted">
        started {when(detail.started_at)} · {detail.ended_at ? `ended ${when(detail.ended_at)}` : "running"}
        {(detail.cost_usd > 0 || detail.tokens > 0) &&
          ` · $${detail.cost_usd.toFixed(4)} · ${detail.tokens.toLocaleString()} tokens`}
      </p>
      <WorktreeBar path={detail.working_dir} branch={detail.branch} sessionId={detail.id} />

      <div className="dtabs">
        {tabs.map((t) => (
          <button
            key={t.key}
            className={`dtab ${tab === t.key ? "on" : ""}`}
            onClick={() => setTab(t.key)}
          >
            {t.label}
            {t.count != null && <span className="dtab-count">{t.count}</span>}
          </button>
        ))}
      </div>

      <div className="dtab-body">
        {tab === "steps" && (
          <>
            <h3 style={{ marginTop: 0 }}>Loop graph <span className="muted" style={{ fontWeight: 400 }}>· drag to arrange · click a step</span></h3>
            <SessionGraph snapshot={detail.snapshot} runs={detail.step_runs} onSelect={setSelected} />

            {step ? (() => {
              // (#10) A top-level phase can be re-run from here (re-drives this phase
              // onward). Only when the session is finished and the selected step is a
              // top-level phase (not a nested child).
              const phaseIdx = detail.snapshot.steps.findIndex((s) => s.id === step.id);
              return (
                <div className="stepdetails">
                  <div className="toolbar">
                    <span className="badge">{step.kind.type}</span>
                    <strong className="grow">{step.name}</strong>
                    {terminal && phaseIdx >= 0 && (
                      <button
                        className="newbtn"
                        title="re-run this phase and everything after it, in the same worktree"
                        onClick={async () => {
                          await api.rerunFrom(detail.id, phaseIdx);
                          onChanged?.();
                        }}
                      >
                        ↻ Re-run from here
                      </button>
                    )}
                    <button className="iconbtn" onClick={() => setSelected(null)}>✕</button>
                  </div>
                  <StepConfig step={step} />
                  {stepRuns.map((r) => (
                    <StepRunRow key={r.id} run={r} />
                  ))}
                  {stepRuns.length === 0 && <p className="muted">Not run yet.</p>}
                </div>
              );
            })() : (
              <p className="muted">Click a step in the graph to see its config and logs.</p>
            )}
          </>
        )}

        {tab === "changes" && (
          diffs.length > 0 ? (
            diffs.map((a) => (
              <ArtifactRow key={a.id} id={a.id} kind={a.kind} path={a.path} meta={a.meta_json} workingDir={detail.working_dir} />
            ))
          ) : (
            <p className="muted">No changes captured yet.</p>
          )
        )}

        {tab === "artifacts" && (
          otherArtifacts.length > 0 ? (
            <ArtifactsPanel artifacts={otherArtifacts} />
          ) : (
            <p className="muted">No artifacts yet — a step can drop files in <code>.loop/artifacts/</code>.</p>
          )
        )}

        {tab === "metrics" && <SessionMetrics detail={detail} />}

        {tab === "config" && <ConfigView snapshot={detail.snapshot} />}
      </div>
    </div>
  );
}

/** The run's recipe snapshot as a readable summary, with a raw-JSON toggle +
 *  copy (the raw blob was unsearchable and hard to scan). (UX-M6) */
function ConfigView({ snapshot }: { snapshot: PipelineDefinition }) {
  const [raw, setRaw] = useState(false);
  const [copied, setCopied] = useState(false);
  const json = JSON.stringify(snapshot, null, 2);
  const budget = (t: Termination) =>
    [
      t.max_iterations != null ? `≤${t.max_iterations} iters` : null,
      t.cost_budget_usd != null ? `≤$${t.cost_budget_usd}` : null,
      t.token_budget != null ? `≤${t.token_budget} tok` : null,
      t.time_budget_secs != null ? `≤${t.time_budget_secs}s` : null,
    ]
      .filter(Boolean)
      .join(" · ");
  return (
    <div>
      <div className="row" style={{ gap: 8, marginBottom: 10 }}>
        <span className="muted">The exact recipe snapshot this run used.</span>
        <span className="spacer" />
        <button
          className="iconbtn"
          onClick={() => navigator.clipboard.writeText(json).then(() => { setCopied(true); setTimeout(() => setCopied(false), 1500); }).catch(() => {})}
        >
          {copied ? "copied ✓" : "copy JSON"}
        </button>
        <button className="iconbtn" onClick={() => setRaw((r) => !r)}>{raw ? "summary" : "raw JSON"}</button>
      </div>
      {raw ? (
        <pre className="snapshot">{json}</pre>
      ) : (
        <div className="cfg">
          <div className="cfg-row"><span className="cfg-k">name</span><span>{snapshot.name}</span></div>
          {snapshot.default_model && <div className="cfg-row"><span className="cfg-k">model</span><span>{snapshot.default_model}</span></div>}
          {snapshot.working_dir && <div className="cfg-row"><span className="cfg-k">working dir</span><span className="mono">{snapshot.working_dir}</span></div>}
          {snapshot.roles.length > 0 && <div className="cfg-row"><span className="cfg-k">roles</span><span>{snapshot.roles.map((r) => r.id).join(", ")}</span></div>}
          <div className="cfg-steps">
            {snapshot.steps.map((s) => (
              <div key={s.id} className="cfg-step">
                <div className="row" style={{ gap: 8 }}>
                  <span className={`badge step-${s.kind.type}`}>{s.kind.type}</span>
                  <strong>{s.name}</strong>
                  {s.kind.type === "loop" && <span className="muted" style={{ fontSize: 12 }}>{budget(s.kind.termination)}</span>}
                </div>
                {(s.kind.type === "loop" || s.kind.type === "parallel") && (
                  <div className="cfg-children">
                    {(s.kind as { steps: StepT[] }).steps.map((c) => (
                      <span key={c.id} className="cfg-child">
                        <span className={`badge step-${c.kind.type}`}>{c.kind.type}</span> {c.name}
                      </span>
                    ))}
                  </div>
                )}
              </div>
            ))}
          </div>
        </div>
      )}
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

function ArtifactRow({ id, kind, path, meta, workingDir }: { id: string; kind: string; path: string; meta?: string | null; workingDir?: string | null }) {
  const [open, setOpen] = useState(false);
  const [content, setContent] = useState<string>("");
  let base: string | undefined;
  if (meta) {
    try { base = JSON.parse(meta).base ?? undefined; } catch { /* ignore */ }
  }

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
      {open && kind === "diff" ? <DiffView text={content} workingDir={workingDir} base={base} /> : open ? <pre className="runlog">{content}</pre> : null}
    </div>
  );
}

/** Per-step metrics (#5), computed from the session's step runs: iterations,
 *  spend, and tokens per step — plus which gates failed how often. */
function SessionMetrics({ detail }: { detail: SessionDetail }) {
  const runs = detail.step_runs;
  if (runs.length === 0) return <p className="muted">No metrics yet — they appear once steps have run.</p>;
  // Group by step_index (a loop re-runs the same step across iterations).
  const byStep = new Map<number, { name: string; kind: string; iters: number; cost: number; tokens: number; fails: number }>();
  for (const r of runs) {
    const g = byStep.get(r.step_index) ?? { name: r.name, kind: r.kind, iters: 0, cost: 0, tokens: 0, fails: 0 };
    g.iters = Math.max(g.iters, r.iteration);
    g.cost += r.cost_usd;
    g.tokens += r.tokens;
    if (r.status === "failed") g.fails += 1;
    byStep.set(r.step_index, g);
  }
  const rows = [...byStep.entries()].sort((a, b) => a[0] - b[0]).map(([, g]) => g);
  return (
    <>
      <h3>Metrics</h3>
      <table className="kpi-table">
        <thead>
          <tr><th>Step</th><th>Iterations</th><th>Fails</th><th>Spend</th><th>Tokens</th></tr>
        </thead>
        <tbody>
          {rows.map((g, i) => (
            <tr key={i}>
              <td><span className="badge" style={{ marginRight: 6 }}>{g.kind}</span>{g.name}</td>
              <td>{g.iters || 1}</td>
              <td>{g.fails > 0 ? g.fails : "—"}</td>
              <td>{g.cost > 0 ? `$${g.cost.toFixed(4)}` : "—"}</td>
              <td>{g.tokens > 0 ? g.tokens.toLocaleString() : "—"}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

function artifactTitle(a: ArtifactRecord): string {
  if (a.meta_json) {
    try {
      const m = JSON.parse(a.meta_json);
      if (m.title) return String(m.title);
    } catch {
      /* fall through */
    }
  }
  return a.path.split("/").pop() || a.kind;
}

/** Tabbed panel for rich step artifacts (#29): chips select, a framed body renders
 *  by type. Untrusted HTML/SVG/Markdown renders in a locked-down iframe. */
function ArtifactsPanel({ artifacts }: { artifacts: ArtifactRecord[] }) {
  const [sel, setSel] = useState<string>(artifacts[0]?.id ?? "");
  const [nonce, setNonce] = useState(0);
  const active = artifacts.find((a) => a.id === sel) ?? artifacts[0];
  return (
    <div className="artpanel">
      <div className="toolbar" style={{ marginBottom: 8 }}>
        <h3 style={{ margin: 0 }}>Artifacts</h3>
        <span className="spacer" />
        <button className="iconbtn" title="reload artifacts" onClick={() => setNonce((n) => n + 1)}>↻</button>
      </div>
      <div className="arttabs">
        {artifacts.map((a) => (
          <button
            key={a.id}
            className={`arttab ${a.id === active.id ? "active" : ""}`}
            onClick={() => setSel(a.id)}
          >
            <span className="badge">{a.kind}</span>
            <span className="arttab-name">{artifactTitle(a)}</span>
          </button>
        ))}
      </div>
      {active && <ArtifactContent key={`${active.id}-${nonce}`} art={active} />}
    </div>
  );
}

function ArtifactContent({ art }: { art: ArtifactRecord }) {
  const [state, setState] = useState<{ loading: boolean; text?: string; dataUrl?: string; err?: string }>({
    loading: true,
  });
  useEffect(() => {
    let live = true;
    (async () => {
      try {
        if (art.kind === "image") {
          const b64 = await api.readArtifactB64(art.id);
          const ext = (art.path.split(".").pop() || "png").toLowerCase();
          const mime = ext === "jpg" ? "jpeg" : ext === "svg" ? "svg+xml" : ext;
          if (live) setState({ loading: false, dataUrl: `data:image/${mime};base64,${b64}` });
        } else {
          const text = await api.readArtifact(art.id);
          if (live) setState({ loading: false, text });
        }
      } catch (e) {
        if (live) setState({ loading: false, err: String(e) });
      }
    })();
    return () => {
      live = false;
    };
  }, [art.id, art.kind, art.path]);

  if (state.loading) return <div className="artframe muted">Loading…</div>;
  if (state.err) return <div className="artframe err">{state.err}</div>;

  if (art.kind === "image" && state.dataUrl) {
    return (
      <div className="artframe artframe-img">
        <img src={state.dataUrl} alt={artifactTitle(art)} />
      </div>
    );
  }
  if (art.kind === "html" || art.kind === "svg" || art.kind === "markdown") {
    const body = state.text || "";
    const doc =
      art.kind === "markdown"
        ? wrapDoc(mdToHtml(body))
        : art.kind === "svg"
          ? wrapDoc(`<div class="center">${body}</div>`)
          : isFullDoc(body)
            ? body
            : wrapDoc(body);
    // sandbox="" → no scripts, no same-origin: the content can't reach the app.
    return <iframe className="artframe artframe-doc" sandbox="" srcDoc={doc} title={artifactTitle(art)} />;
  }
  if (art.kind === "chart") {
    return <ChartView text={state.text || ""} />;
  }
  if (art.kind === "json") {
    let pretty = state.text || "";
    try {
      pretty = JSON.stringify(JSON.parse(pretty), null, 2);
    } catch {
      /* leave as-is */
    }
    return <pre className="artframe artcode">{pretty}</pre>;
  }
  return <pre className="artframe artcode">{state.text || "(empty)"}</pre>;
}

type ChartPoint = { label: string; value: number };
type ChartSpec = { type?: string; title?: string; data?: ChartPoint[] };

/** Built-in, dependency-free renderer for a `.chart.json` spec:
 *  { "type": "bar"|"line", "title": "...", "data": [{"label","value"}, ...] }.
 *  Drawn as themed SVG from numeric data only (no external lib, no HTML). */
function ChartView({ text }: { text: string }) {
  let spec: ChartSpec = {};
  try {
    spec = JSON.parse(text);
  } catch {
    return <pre className="artframe artcode">Invalid chart JSON:{"\n\n"}{text}</pre>;
  }
  const data = (spec.data || []).filter((d) => d && typeof d.value === "number");
  if (data.length === 0) return <pre className="artframe artcode">{text || "(empty chart)"}</pre>;

  const W = 680;
  const H = 300;
  const pad = 40;
  const slot = (W - pad * 2) / data.length;
  const max = Math.max(...data.map((d) => d.value), 0) || 1;
  const yOf = (v: number) => H - pad - (v / max) * (H - pad * 2);
  const isLine = spec.type === "line";

  return (
    <div className="artframe" style={{ padding: 16 }}>
      {spec.title && <div className="chart-title">{spec.title}</div>}
      <svg viewBox={`0 0 ${W} ${H}`} width="100%" className="chartsvg">
        <line className="chart-axis" x1={pad} y1={H - pad} x2={W - pad} y2={H - pad} />
        <line className="chart-axis" x1={pad} y1={pad} x2={pad} y2={H - pad} />
        {isLine ? (
          <polyline
            className="chart-line"
            points={data.map((d, i) => `${pad + slot * i + slot / 2},${yOf(d.value)}`).join(" ")}
          />
        ) : (
          data.map((d, i) => (
            <rect
              key={i}
              className="chart-bar"
              x={pad + slot * i + slot * 0.15}
              y={yOf(d.value)}
              width={slot * 0.7}
              height={H - pad - yOf(d.value)}
              rx={3}
            />
          ))
        )}
        {data.map((d, i) => (
          <text key={i} className="chart-label" x={pad + slot * i + slot / 2} y={H - pad + 16} textAnchor="middle">
            {d.label}
          </text>
        ))}
      </svg>
    </div>
  );
}

function isFullDoc(s: string): boolean {
  const h = s.slice(0, 200).toLowerCase();
  return h.includes("<!doctype") || h.includes("<html");
}

/** Wrap an HTML fragment in a clean, theme-agnostic "document" shell (a white
 *  sheet) so Markdown/SVG/fragment reports read consistently in either theme. */
function wrapDoc(inner: string): string {
  return `<!doctype html><html><head><meta charset="utf-8"><style>
    :root{color-scheme:light}
    body{margin:0;padding:20px;background:#fff;color:#1c1c28;
      font:14px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;}
    h1,h2,h3{color:#2a2a3a;margin:1.2em 0 .5em;line-height:1.25}
    h1{font-size:1.5em}h2{font-size:1.25em}h3{font-size:1.1em}
    code{background:#f0f0f5;padding:.1em .35em;border-radius:4px;font-size:.9em}
    pre{background:#f6f6fb;padding:12px;border-radius:8px;overflow:auto}
    pre code{background:none;padding:0}
    a{color:#5b5bd6}
    table{border-collapse:collapse;width:100%;margin:.6em 0}
    th,td{border:1px solid #e3e3ee;padding:6px 10px;text-align:left}
    th{background:#f6f6fb}
    img,svg{max-width:100%}
    .center{display:flex;justify-content:center}
    blockquote{margin:.6em 0;padding:.2em 1em;border-left:3px solid #d7d7e6;color:#555}
  </style></head><body>${inner}</body></html>`;
}

/** Tiny, dependency-free Markdown → HTML. Output is shown only inside the
 *  sandboxed (no-script, no-same-origin) iframe, so raw HTML is safe to pass. */
function mdToHtml(md: string): string {
  const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  const inline = (t: string) =>
    esc(t)
      .replace(/`([^`]+)`/g, "<code>$1</code>")
      .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
      .replace(/\*([^*]+)\*/g, "<em>$1</em>")
      .replace(/\[([^\]]+)\]\(([^)]+)\)/g, '<a href="$2" rel="noopener">$1</a>');
  const lines = md.replace(/\r\n/g, "\n").split("\n");
  const out: string[] = [];
  let i = 0;
  let listTag: "ul" | "ol" | null = null;
  const closeList = () => {
    if (listTag) {
      out.push(`</${listTag}>`);
      listTag = null;
    }
  };
  const isTableRow = (l: string) => /^\s*\|.*\|\s*$/.test(l);
  const cells = (l: string) => l.trim().replace(/^\||\|$/g, "").split("|").map((c) => c.trim());
  while (i < lines.length) {
    const line = lines[i];
    if (line.startsWith("```")) {
      closeList();
      const buf: string[] = [];
      i++;
      while (i < lines.length && !lines[i].startsWith("```")) {
        buf.push(lines[i]);
        i++;
      }
      i++;
      out.push(`<pre><code>${esc(buf.join("\n"))}</code></pre>`);
      continue;
    }
    const h = line.match(/^(#{1,4})\s+(.*)$/);
    if (h) {
      closeList();
      out.push(`<h${h[1].length}>${inline(h[2])}</h${h[1].length}>`);
      i++;
      continue;
    }
    // Pipe table: a header row followed by a |---|---| separator.
    if (isTableRow(line) && i + 1 < lines.length && /^\s*\|[\s:|-]+\|\s*$/.test(lines[i + 1])) {
      closeList();
      const head = cells(line);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && isTableRow(lines[i])) {
        rows.push(cells(lines[i]));
        i++;
      }
      const th = head.map((c) => `<th>${inline(c)}</th>`).join("");
      const body = rows
        .map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join("")}</tr>`)
        .join("");
      out.push(`<table><thead><tr>${th}</tr></thead><tbody>${body}</tbody></table>`);
      continue;
    }
    // Blockquote: collect consecutive `>` lines.
    if (/^\s*>\s?/.test(line)) {
      closeList();
      const buf: string[] = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
        buf.push(inline(lines[i].replace(/^\s*>\s?/, "")));
        i++;
      }
      out.push(`<blockquote>${buf.join("<br>")}</blockquote>`);
      continue;
    }
    const ol = /^\s*\d+\.\s+/.test(line);
    const ul = /^\s*[-*]\s+/.test(line);
    if (ol || ul) {
      const want = ol ? "ol" : "ul";
      if (listTag !== want) {
        closeList();
        out.push(`<${want}>`);
        listTag = want;
      }
      out.push(`<li>${inline(line.replace(/^\s*(?:\d+\.|[-*])\s+/, ""))}</li>`);
      i++;
      continue;
    }
    if (line.trim() === "") {
      closeList();
      i++;
      continue;
    }
    closeList();
    out.push(`<p>${inline(line)}</p>`);
    i++;
  }
  closeList();
  return out.join("\n");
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

function DiffView({ text, workingDir, base }: { text: string; workingDir?: string | null; base?: string }) {
  const files = useMemo(() => parseDiff(text), [text]);
  const adds = files.reduce((s, f) => s + f.adds, 0);
  const dels = files.reduce((s, f) => s + f.dels, 0);
  return (
    <div className="diffwrap">
      <div className="row" style={{ alignItems: "baseline", gap: 10, padding: "4px 2px" }}>
        <span className="muted">{files.length} file{files.length !== 1 ? "s" : ""} changed</span>
        {base && <span className="muted mono" style={{ fontSize: 11 }}>from {base.slice(0, 8)}</span>}
        <span style={{ color: "var(--diff-add)" }}>+{adds}</span>
        <span style={{ color: "var(--diff-del)" }}>−{dels}</span>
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
  const [limit, setLimit] = useState(MAX_FILE_LINES);
  const shown = open ? file.lines.slice(0, limit) : [];
  const extra = file.lines.length - limit;
  return (
    <div className="difffile">
      <div className="row" style={{ cursor: "pointer", gap: 8, alignItems: "center" }} onClick={() => setOpen(!open)}>
        <span>{open ? "▾" : "▸"}</span>
        <span className="grow mono" style={{ fontSize: 11 }}>{file.path}</span>
        <span style={{ color: "var(--diff-add)" }}>+{file.adds}</span>
        <span style={{ color: "var(--diff-del)" }}>−{file.dels}</span>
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
            <span
              className="dl meta"
              style={{ cursor: "pointer", textDecoration: "underline" }}
              onClick={() => setLimit((n) => n + MAX_FILE_LINES)}
            >
              … show {Math.min(extra, MAX_FILE_LINES)} more of {extra} (or open in editor){"\n"}
            </span>
          )}
        </pre>
      )}
    </div>
  );
}

function StepRunRow({ run }: { run: { id: string; name: string; kind: string; status: string; exit_code: number | null; started_at: string; ended_at: string | null; iteration: number } }) {
  const [open, setOpen] = useState(false);
  const [log, setLog] = useState<string>("");
  const [detailed, setDetailed] = useState(() => localStorage.getItem("lh_log_detail") !== "0");

  function toggleDetail(e: React.MouseEvent) {
    e.stopPropagation();
    setDetailed((d) => {
      localStorage.setItem("lh_log_detail", d ? "0" : "1");
      return !d;
    });
  }

  const shown = useMemo(() => {
    const out: { text: string; cls: string }[] = [];
    for (const raw of log.split("\n")) {
      const c = classifyLogLine(raw);
      if (!detailed && c.detail) continue;
      out.push({ text: c.text, cls: LOG_KIND_CLASS[c.kind] });
    }
    return out;
  }, [log, detailed]);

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
        {open && (
          <button className="iconbtn" title={detailed ? "Hide tool-result detail" : "Show tool-result detail"} onClick={toggleDetail}>
            {detailed ? "Compact" : "Detailed"}
          </button>
        )}
        <span>{open ? "▾" : "▸"}</span>
      </div>
      {open && (
        <pre className="runlog">
          {shown.map((l, i) => (
            <span key={i} className={`ll ${l.cls}`}>{l.text}{"\n"}</span>
          ))}
        </pre>
      )}
    </div>
  );
}
