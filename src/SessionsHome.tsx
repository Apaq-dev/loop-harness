import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type Repo, type SessionDetail, type SessionSummary } from "./api";
import type { PipelineSummary } from "./types";
import { Icon } from "./icons";
import { ChatView } from "./ChatView";
import { SessionDetailView } from "./SessionsView";
import { CheckpointChat } from "./CheckpointChat";
import { LiveActivity } from "./LiveActivity";

type Mode =
  | { kind: "grid" }
  | { kind: "new" }
  | { kind: "chat"; id: string | null }
  | { kind: "pipeline"; id: string };

function rel(ts: string): string {
  const d = Date.now() - new Date(ts).getTime();
  if (d < 60_000) return "just now";
  if (d < 3_600_000) return `${Math.floor(d / 60_000)}m ago`;
  if (d < 86_400_000) return `${Math.floor(d / 3_600_000)}h ago`;
  return new Date(ts).toLocaleDateString();
}

/** Human status word: "blocked" for a checkpoint, "stalled" for an interrupted run. */
function statusLabel(s: SessionSummary): string {
  if (s.status === "waiting") return "blocked";
  if (s.status === "interrupted") return "stalled";
  return s.status;
}

/** Minimal "what it's doing": the current step's name, falling back to N/M. */
function progressText(s: SessionSummary): string {
  if (s.kind === "chat") return "conversation";
  if (s.current_step_name) return s.current_step_name;
  if (s.current_step != null) return `step ${s.current_step + 1}/${s.total_steps}`;
  return `${s.total_steps} steps`;
}

export function SessionsHome({
  openChatId,
  onConsumedOpen,
}: {
  openChatId?: string | null;
  onConsumedOpen?: () => void;
}) {
  const [mode, setMode] = useState<Mode>({ kind: "grid" });

  useEffect(() => {
    if (openChatId) {
      setMode({ kind: "chat", id: openChatId });
      onConsumedOpen?.();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [openChatId]);

  // The topbar "＋ New" opens the new-session drill-down from any view.
  useEffect(() => {
    const h = () => setMode({ kind: "new" });
    window.addEventListener("lh:new-session", h);
    return () => window.removeEventListener("lh:new-session", h);
  }, []);

  if (mode.kind === "new") {
    return (
      <NewSessionPanel
        onLoop={(id) => setMode({ kind: "pipeline", id })}
        onChat={() => setMode({ kind: "chat", id: null })}
        onClose={() => setMode({ kind: "grid" })}
      />
    );
  }
  if (mode.kind === "chat") {
    return (
      <ChatView
        sessionId={mode.id}
        onCreated={(id) => setMode({ kind: "chat", id })}
        onClose={() => setMode({ kind: "grid" })}
      />
    );
  }
  if (mode.kind === "pipeline") {
    return <PipelineDetail id={mode.id} onClose={() => setMode({ kind: "grid" })} />;
  }
  return <Grid onOpen={setMode} />;
}

/**
 * The "+ New session" drill-down: give an initial prompt, pick a loop, start —
 * then drill straight into the new session. (Or just chat.)
 */
function NewSessionPanel({
  onLoop,
  onChat,
  onClose,
}: {
  onLoop: (id: string) => void;
  onChat: () => void;
  onClose: () => void;
}) {
  const [repos, setRepos] = useState<Repo[]>([]);
  const [repoId, setRepoId] = useState<string>(() => localStorage.getItem("lh_last_repo") ?? "");
  const [recipes, setRecipes] = useState<PipelineSummary[]>([]);
  const [recipeId, setRecipeId] = useState("");
  const [task, setTask] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.listRepos().then((rs) => {
      setRepos(rs);
      setRepoId((cur) => (cur && rs.some((r) => r.id === cur) ? cur : rs[0]?.id ?? ""));
    }).catch(() => {});
    api.listPipelines().then(setRecipes).catch(() => {});
  }, []);

  // Loops belonging to the chosen repo (legacy repo-less loops show everywhere).
  const repoRecipes = recipes.filter((r) => !repoId || !r.repo_id || r.repo_id === repoId);
  useEffect(() => {
    setRecipeId((cur) => (repoRecipes.some((r) => r.id === cur) ? cur : repoRecipes[0]?.id ?? ""));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [repoId, recipes]);

  async function start() {
    if (!recipeId || busy) return;
    setBusy(true);
    setError(null);
    try {
      if (repoId) localStorage.setItem("lh_last_repo", repoId);
      const sid = await api.runPipeline(recipeId, task || undefined);
      onLoop(sid); // drill straight into the new session
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }

  return (
    <div className="main" style={{ maxWidth: 720 }}>
      <div className="toolbar">
        <button className="iconbtn" onClick={onClose}>← Sessions</button>
        <h1 style={{ margin: 0 }}>New session</h1>
      </div>

      <div className="quickstart">
        <textarea
          className="qs-task"
          value={task}
          autoFocus
          placeholder="What do you want done?  e.g. “fix the failing auth test” — ⌘⏎ to start"
          onChange={(e) => setTask(e.target.value)}
          onKeyDown={(e) => {
            if ((e.metaKey || e.ctrlKey) && e.key === "Enter") start();
          }}
        />
        <div className="qs-row">
          {repos.length > 1 && (
            <select value={repoId} onChange={(e) => setRepoId(e.target.value)} title="which repo to run against">
              {repos.map((r) => (
                <option key={r.id} value={r.id}>{r.label}</option>
              ))}
            </select>
          )}
          {repoRecipes.length > 0 ? (
            <>
              <select value={recipeId} onChange={(e) => setRecipeId(e.target.value)} title="which loop to run">
                {repoRecipes.map((r) => (
                  <option key={r.id} value={r.id}>{r.name}</option>
                ))}
              </select>
              <button className="qs-start" onClick={start} disabled={busy || !recipeId}>
                {busy ? "Starting…" : "▶ Start loop"}
              </button>
            </>
          ) : (
            <span className="muted">
              No loops in this repo yet — add one in <strong>Repos</strong> to run on your task.
            </span>
          )}
          <span className="spacer" />
          <button className="qs-chat newbtn" onClick={onChat}><Icon name="chat" size={15} /> Just chat</button>
        </div>
        {error && <p className="err">{error}</p>}
      </div>
    </div>
  );
}

function Grid({ onOpen }: { onOpen: (m: Mode) => void }) {
  const [list, setList] = useState<SessionSummary[]>([]);
  const [dense, setDense] = useState(() => localStorage.getItem("lh_dense") === "1");
  const [confirmDel, setConfirmDel] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [renameId, setRenameId] = useState<string | null>(null);
  const [renameVal, setRenameVal] = useState("");
  const [recipes, setRecipes] = useState<PipelineSummary[]>([]);
  const [demoBusy, setDemoBusy] = useState(false);
  const [demoErr, setDemoErr] = useState<string | null>(null);
  // A recipe to showcase from the empty state — prefer one named "demo".
  const demo = recipes.find((r) => /demo/i.test(r.name)) ?? recipes[0];

  async function runDemo() {
    if (!demo || demoBusy) return;
    setDemoBusy(true);
    setDemoErr(null);
    try {
      const sid = await api.runPipeline(demo.id);
      onOpen({ kind: "pipeline", id: sid });
    } catch (e) {
      setDemoErr(String(e));
      setDemoBusy(false);
    }
  }

  function toggleDense() {
    setDense((d) => {
      localStorage.setItem("lh_dense", d ? "0" : "1");
      return !d;
    });
  }

  async function refresh() {
    setList(await api.listSessions());
  }

  useEffect(() => {
    refresh();
    api.listPipelines().then(setRecipes).catch(() => {});
    // Refresh on status changes + a slow poll. NOT on every run:step — that
    // fired a full list reload per step during live runs (perf).
    const subs = [
      listen("chat:status", () => refresh()),
      listen("run:status", () => refresh()),
    ];
    const iv = setInterval(refresh, 3000);
    return () => {
      subs.forEach((s) => s.then((f) => f()));
      clearInterval(iv);
    };
  }, []);

  const q = query.trim().toLowerCase();
  const matches = (s: SessionSummary) =>
    !q || [s.title, s.task, s.branch, s.name, s.repo].some((v) => v?.toLowerCase().includes(q));
  const shown = list.filter(matches);
  const repoCount = new Set(shown.map((s) => s.repo).filter(Boolean)).size;
  const waiting = shown.filter((s) => s.status === "waiting");
  const active = shown.filter((s) => s.status === "running");
  const rest = shown.filter((s) => s.status !== "running" && s.status !== "waiting");

  const titleOf = (s: SessionSummary) =>
    s.title || (s.task ? `${s.name} · ${s.task}` : s.name || "(untitled)");

  function startRename(e: React.MouseEvent, s: SessionSummary) {
    e.stopPropagation();
    setRenameId(s.id);
    setRenameVal(s.title ?? "");
  }
  async function saveRename(id: string) {
    const v = renameVal.trim();
    setRenameId(null);
    try {
      await api.renameSession(id, v);
    } catch {
      /* ignore */
    }
    refresh();
  }

  async function del(e: React.MouseEvent, id: string) {
    e.stopPropagation();
    setConfirmDel(null);
    // Delete now also removes the worktree + on-disk logs/diffs. The backend
    // refuses a live session; we also hide the button for those (below).
    try {
      await api.deleteSession(id);
    } catch {
      /* ignore — e.g. a race where it went live */
    }
    refresh();
  }

  const openOf = (s: SessionSummary) => () =>
    onOpen(s.kind === "chat" ? { kind: "chat", id: s.id } : { kind: "pipeline", id: s.id });

  function card(s: SessionSummary) {
    return (
      <div
        key={s.id}
        className={`scard ${s.status === "running" ? "scard-active" : ""} ${s.status === "waiting" ? "scard-waiting" : ""}`}
        onClick={openOf(s)}
      >
        <div className="scard-top">
          <span className={`badge ${s.kind === "chat" ? "step-agent" : "step-loop"}`}>
            {s.kind === "chat" ? "chat" : "loop"}
          </span>
          <span className="spacer" />
          <span className={`chip chip-${s.status}`}>{statusLabel(s)}</span>
          <button
            className="iconbtn scard-del"
            title="rename"
            aria-label="rename session"
            onClick={(e) => startRename(e, s)}
          >
            ✎
          </button>
          {confirmDel === s.id ? (
            <span className="row" style={{ gap: 4 }}>
              <button className="iconbtn" title="confirm delete" onClick={(e) => { e.stopPropagation(); setConfirmDel(null); del(e, s.id); }}>✓ delete</button>
              <button className="iconbtn" onClick={(e) => { e.stopPropagation(); setConfirmDel(null); }}>cancel</button>
            </span>
          ) : (
            <button
              className="iconbtn scard-del"
              title={s.status === "running" || s.status === "waiting" ? "stop & delete" : "delete session + worktree"}
              aria-label="delete session"
              onClick={(e) => { e.stopPropagation(); setConfirmDel(s.id); }}
            >
              ✕
            </button>
          )}
        </div>
        {renameId === s.id ? (
          <input
            className="scard-rename"
            autoFocus
            value={renameVal}
            placeholder={s.task ? `${s.name} · ${s.task}` : s.name}
            onClick={(e) => e.stopPropagation()}
            onChange={(e) => setRenameVal(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") saveRename(s.id);
              if (e.key === "Escape") setRenameId(null);
            }}
            onBlur={() => saveRename(s.id)}
          />
        ) : (
          <div className="scard-title">{titleOf(s)}</div>
        )}
        <div className="scard-meta muted">
          {s.repo && <span className="repo-tag">{s.repo}</span>}
          {s.branch ? `${s.branch} · ` : ""}
          {progressText(s)}
          {" · "}
          {s.cost_usd > 0 ? `$${s.cost_usd.toFixed(3)} · ` : ""}
          <span title={new Date(s.started_at).toLocaleString()}>{rel(s.started_at)}</span>
        </div>
      </div>
    );
  }

  // Compact one-line row for watching many sessions at once.
  function row(s: SessionSummary) {
    return (
      <div key={s.id} className="srow" onClick={openOf(s)}>
        <span className={`chip chip-${s.status} srow-status`}>{statusLabel(s)}</span>
        {renameId === s.id ? (
          <input
            className="grow"
            autoFocus
            value={renameVal}
            placeholder={s.task ? `${s.name} · ${s.task}` : s.name}
            onClick={(e) => e.stopPropagation()}
            onChange={(e) => setRenameVal(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") saveRename(s.id);
              if (e.key === "Escape") setRenameId(null);
            }}
            onBlur={() => saveRename(s.id)}
          />
        ) : (
          <span className="srow-name">{titleOf(s)}</span>
        )}
        {s.repo && <span className="repo-tag">{s.repo}</span>}
        <span className="srow-step muted">{progressText(s)}</span>
        <span className="spacer" />
        {s.cost_usd > 0 && <span className="muted srow-cost">${s.cost_usd.toFixed(3)}</span>}
        <span className="muted srow-age" title={new Date(s.started_at).toLocaleString()}>{rel(s.started_at)}</span>
        <button className="iconbtn" title="rename" aria-label="rename session" onClick={(e) => startRename(e, s)}>✎</button>
        {confirmDel === s.id ? (
          <>
            <button className="iconbtn" title="confirm delete" onClick={(e) => { e.stopPropagation(); setConfirmDel(null); del(e, s.id); }}>✓</button>
            <button className="iconbtn" title="cancel" onClick={(e) => { e.stopPropagation(); setConfirmDel(null); }}>✕</button>
          </>
        ) : (
          <button className="iconbtn" title="delete session + worktree" aria-label="delete session" onClick={(e) => { e.stopPropagation(); setConfirmDel(s.id); }}>✕</button>
        )}
      </div>
    );
  }

  const render = dense ? row : card;
  const wrap = dense ? "slist" : "sgrid";

  return (
    <div className="shome">
      <div className="toolbar">
        <h1 style={{ margin: 0 }}>Sessions</h1>
        <span className="muted">
          {active.length} running{waiting.length > 0 ? ` · ${waiting.length} blocked` : ""}
          {repoCount > 1 ? ` · ${repoCount} repos` : ""}
        </span>
        <span className="spacer" />
        <input
          className="grow"
          style={{ maxWidth: 220 }}
          placeholder="Search title, task, branch, repo…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <button className="iconbtn" title={dense ? "Card view" : "Compact view"} onClick={toggleDense}>
          <Icon name={dense ? "grid" : "list"} size={16} />
        </button>
        <button className="qs-start newbtn" onClick={() => onOpen({ kind: "new" })}>
          <Icon name="plus" size={15} /> New session
        </button>
      </div>

      {waiting.length > 0 && (
        <>
          <h3 className="h3-wait">Blocked — needs you</h3>
          <div className={wrap}>{waiting.map(render)}</div>
        </>
      )}

      {active.length > 0 && (
        <>
          <h3>Running</h3>
          <div className={wrap}>{active.map(render)}</div>
        </>
      )}

      {rest.length > 0 && <h3>Recent</h3>}
      <div className={wrap}>
        {rest.map(render)}
        {list.length === 0 && (
          <div className="getstarted">
            <h2 style={{ margin: "0 0 6px" }}>Run your first loop</h2>
            <p className="muted" style={{ margin: "0 0 14px", maxWidth: 520 }}>
              A loop drives an AI agent through a recipe — plan, implement, test — retrying against
              your gates and pausing at checkpoints so you can steer.
            </p>
            <div className="row" style={{ gap: 10 }}>
              <button className="qs-start newbtn" onClick={() => onOpen({ kind: "new" })}>
                <Icon name="plus" size={15} /> New session
              </button>
              {demo && (
                <button className="btn" onClick={runDemo} disabled={demoBusy}>
                  {demoBusy ? "Starting…" : `▶ Try the demo · ${demo.name}`}
                </button>
              )}
            </div>
            {demoErr && <p className="err" style={{ marginTop: 10 }}>{demoErr}</p>}
            {!demo && (
              <p className="muted" style={{ fontSize: 13, marginTop: 12 }}>
                No recipes yet —{" "}
                <button
                  className="linklike"
                  onClick={() => window.dispatchEvent(new CustomEvent("lh:navigate", { detail: "repos" }))}
                >
                  open Repos
                </button>{" "}
                to add one (use <strong>Write docs + example</strong> to scaffold starters).
              </p>
            )}
          </div>
        )}
        {list.length > 0 && shown.length === 0 && (
          <div className="placeholder">No sessions match “{query}”.</div>
        )}
      </div>
    </div>
  );
}

function PipelineDetail({ id, onClose }: { id: string; onClose: () => void }) {
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [steer, setSteer] = useState("");
  const [steerMsg, setSteerMsg] = useState<string | null>(null);

  async function sendSteer() {
    const text = steer.trim();
    if (!text) return;
    try {
      await api.steerSession(id, text);
      setSteer("");
      setSteerMsg("Queued — applies on the next step.");
      setTimeout(() => setSteerMsg(null), 4000);
    } catch (e) {
      setSteerMsg(`Couldn't steer: ${e}`);
    }
  }
  const idRef = useRef(id);
  idRef.current = id;

  async function load() {
    try {
      setDetail(await api.getSession(id));
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    load();
    const subs = [
      listen("run:step", () => load()),
      listen("run:status", () => load()),
      // A checkpoint chat turn just finished → the diff was recaptured; reload
      // so the Changes tab reflects the agent's live edits. (#1)
      listen("chat:status", () => load()),
    ];
    return () => subs.forEach((s) => s.then((f) => f()));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);

  return (
    <div className="main" style={{ height: "100%" }}>
      <div className="toolbar">
        <button className="iconbtn" onClick={onClose}>← Sessions</button>
        <span className="spacer" />
        {detail?.status === "running" && (
          <button onClick={() => api.stopSession(id)}>■ Stop</button>
        )}
        {(detail?.status === "interrupted" || detail?.status === "failed") && (
          <button
            onClick={async () => {
              try {
                await api.resumeSession(id);
                load();
              } catch (e) {
                setError(String(e));
              }
            }}
          >
            ▶ Resume
          </button>
        )}
      </div>
      {error && (
        <div className="card" style={{ margin: "0 4px 10px" }}>
          <div className="err" style={{ marginBottom: 6 }}>Couldn't load this session.</div>
          <div className="muted" style={{ fontSize: 11, marginBottom: 8 }}>{error}</div>
          <button onClick={() => { setError(null); load(); }}>↻ Retry</button>
        </div>
      )}
      {!detail && !error && <p className="muted" style={{ padding: "0 4px" }}>Loading session…</p>}
      {(detail?.status === "interrupted" || detail?.status === "failed") && (
        <p className="muted" style={{ padding: "0 4px" }}>
          This run {detail?.status === "failed" ? "failed" : "stopped"} at step{" "}
          {(detail.current_step ?? 0) + 1}. Resume re-runs from there using the saved config and
          working dir.
        </p>
      )}
      {detail?.status === "running" && (
        <div className="row" style={{ padding: "0 4px 8px", gap: 8, flexWrap: "wrap" }}>
          <input
            className="grow"
            value={steer}
            placeholder="steer the running agent — applied on the next step as {{guidance}}"
            onChange={(e) => setSteer(e.target.value)}
            onKeyDown={(e) => { if (e.key === "Enter") sendSteer(); }}
          />
          <button disabled={!steer.trim()} onClick={sendSteer}>Steer</button>
          {steerMsg && <span className="ok" style={{ fontSize: 12, width: "100%" }}>{steerMsg}</span>}
        </div>
      )}
      {detail?.status === "waiting" && (() => {
        const cur = detail.current_step != null ? detail.snapshot.steps[detail.current_step] : undefined;
        // (#2) Surface the checkpoint's own message (on the wait step itself).
        let waitMsg: string | undefined;
        if (cur?.kind.type === "loop") {
          const w = cur.kind.steps.find((s) => s.kind.type === "wait");
          if (w && w.kind.type === "wait") waitMsg = w.kind.message ?? undefined;
        } else if (cur?.kind.type === "wait") {
          waitMsg = cur.kind.message ?? undefined;
        }
        // The feedback box is replaced by an embedded chat with the paused agent
        // (converse + edit in place); Approve resumes the loop, Stop kills it.
        return (
          <CheckpointChat
            sessionId={id}
            waitMessage={waitMsg}
            onApproved={load}
          />
        );
      })()}
      {/* During a checkpoint the embedded chat carries the conversation, so the
          redundant live feed is hidden; it shows only while actively running. */}
      {detail && detail.status === "running" && <LiveActivity sessionId={id} />}
      {detail && <SessionDetailView detail={detail} />}
    </div>
  );
}
