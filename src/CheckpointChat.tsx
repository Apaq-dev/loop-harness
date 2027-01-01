import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type ChatEvent, type ChatMessage, type ChatStatusEvent, type ChatStream } from "./api";
import { useStickToBottom } from "./useStickToBottom";
import { TermLine } from "./TermLine";

/**
 * The checkpoint console: an embedded chat with the loop's paused agent. Each
 * message resumes that agent in its worktree (edits allowed) and streams the
 * reply, so the dev iterates live; Approve resumes the loop, Stop kills the run.
 *
 * Layout follows the UX spec: a bounded flex-column card — fixed header, the
 * transcript scrolls internally, the action band is pinned to the bottom so
 * Approve never scrolls away.
 */
export function CheckpointChat({
  sessionId,
  waitMessage,
  onApproved,
}: {
  sessionId: string;
  waitMessage?: string;
  onApproved: () => void;
}) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [status, setStatus] = useState<"idle" | "running">("idle");
  const [input, setInput] = useState("");
  const [streamText, setStreamText] = useState("");
  const [streamThink, setStreamThink] = useState("");
  const [confirmStop, setConfirmStop] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const { ref: logRef, atBottom, onScroll, jump } = useStickToBottom<HTMLDivElement>([messages, streamText, streamThink]);
  const sidRef = useRef(sessionId);
  sidRef.current = sessionId;

  useEffect(() => {
    api.listChatMessages(sessionId).then(setMessages).catch(() => {});
    const subs = [
      listen<ChatStream>("chat:stream", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (e.payload.kind === "thinking") setStreamThink((t) => t + e.payload.delta);
        else setStreamText((t) => t + e.payload.delta);
      }),
      listen<ChatEvent>("chat:event", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (!e.payload.text && !e.payload.tool) return; // echo ping
        setStreamText("");
        setStreamThink("");
        setMessages((m) => [
          ...m,
          {
            id: `live-${m.length}-${Date.now()}`,
            role: e.payload.role,
            content: e.payload.text,
            meta_json: e.payload.tool ? JSON.stringify({ tool: e.payload.tool }) : null,
            created_at: new Date().toISOString(),
          },
        ]);
      }),
      listen<ChatStatusEvent>("chat:status", (e) => {
        if (e.payload.session_id === sidRef.current) {
          setStatus(e.payload.status === "running" ? "running" : "idle");
        }
      }),
    ];
    return () => subs.forEach((s) => s.then((f) => f()));
  }, [sessionId]);

  // (#3) Distinct files the agent edited *during this checkpoint conversation*
  // — read off the Edit/Write tool calls in the transcript (no extra git spawn).
  const editedFiles = useMemo(() => {
    const files = new Set<string>();
    for (const m of messages) {
      if (m.role !== "tool" || !m.meta_json || !m.content) continue;
      const tool = JSON.parse(m.meta_json).tool as string | undefined;
      if (tool && (tool === "Edit" || tool === "Write" || tool === "NotebookEdit")) files.add(m.content);
    }
    return files.size;
  }, [messages]);

  async function send() {
    const text = input.trim();
    if (!text || status === "running") return;
    setInput("");
    setMessages((m) => [
      ...m,
      { id: `u-${Date.now()}`, role: "user", content: text, meta_json: null, created_at: new Date().toISOString() },
    ]);
    setErr(null);
    try {
      await api.sendCheckpointMessage(sessionId, text);
    } catch (e) {
      // If the command fails before streaming starts, no error event arrives —
      // surface it so the message doesn't just sit there looking hung. (UX-M8)
      setErr(String(e));
    }
  }

  async function approve() {
    if (status === "running" || busy) return;
    setBusy(true);
    setErr(null);
    try {
      await api.continueSession(sessionId, undefined, true);
      onApproved();
    } catch (e) {
      setErr(String(e));
      setBusy(false);
    }
  }

  async function stop() {
    try {
      await api.stopSession(sessionId);
      onApproved();
    } catch {
      /* ignore */
    }
  }

  function onKey(e: React.KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  }

  const empty = messages.length === 0 && !waitMessage;

  return (
    <div className="ckpt">
      <div className="ckpt-head">
        <span className={`ckpt-dot ${status === "running" ? "on" : ""}`} />
        <strong>{status === "running" ? "Agent working…" : "Paused for review"}</strong>
        <span className="muted"> — iterate with the agent, or continue the loop.</span>
        {editedFiles > 0 && (
          <>
            <span className="spacer" style={{ flex: 1 }} />
            <span className="ckpt-edited" title="files the agent edited during this checkpoint">
              ✎ {editedFiles} file{editedFiles === 1 ? "" : "s"}
            </span>
          </>
        )}
      </div>

      <div className="ckpt-log term" ref={logRef} onScroll={onScroll}>
        {waitMessage && (
          <div className="term-line term-note">
            <span className="term-hash">#</span>
            <span className="term-text">{waitMessage}</span>
          </div>
        )}
        {empty && (
          <div className="term-line term-note">
            <span className="term-hash">#</span>
            <span className="term-text">Agent paused here. Send a message to iterate, or approve to continue.</span>
          </div>
        )}
        {messages.map((m) => (
          <TermLine key={m.id} msg={m} />
        ))}
        {streamThink && (
          <div className="term-line term-think">
            <span className="term-text">{streamThink}</span>
          </div>
        )}
        {streamText && (
          <div className="term-line term-assistant">
            <span className="term-dot">⏺</span>
            <span className="term-text">{streamText}<span className="term-cursor">▌</span></span>
          </div>
        )}
        {status === "running" && !streamText && !streamThink && (
          <div className="term-line term-think">
            <span className="term-text">working<span className="term-cursor">▌</span></span>
          </div>
        )}
        {!atBottom && (
          <button className="jump-latest" onClick={jump} title="scroll to newest">⌄ jump to latest</button>
        )}
      </div>

      <div className="ckpt-actions">
        <div className="ckpt-input term">
          <span className="term-caret">›</span>
          <textarea
            className="term-input"
            value={input}
            placeholder={status === "running" ? "agent working…" : "message the agent…  (⏎ send · ⇧⏎ newline)"}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={onKey}
          />
          {status === "running" ? (
            <button title="interrupt this reply" onClick={() => api.stopChat(sessionId).catch(() => {})}>■</button>
          ) : (
            <button className="btn primary" onClick={send} disabled={!input.trim()}>Send</button>
          )}
        </div>
        {err && <div className="err" style={{ fontSize: 12 }}>{err}</div>}
        <div className="row">
          <button
            className="btn primary"
            disabled={status === "running" || busy}
            title={status === "running" ? "Wait for the agent to finish." : "resume the loop past this checkpoint"}
            onClick={approve}
          >
            ✓ Approve &amp; continue
          </button>
          <span className="spacer" />
          {confirmStop ? (
            <span className="row" style={{ gap: 4 }}>
              <button className="btn danger" onClick={stop}>■ Stop run?</button>
              <button className="iconbtn" onClick={() => setConfirmStop(false)}>cancel</button>
            </span>
          ) : (
            <button className="btn ghost-danger" onClick={() => setConfirmStop(true)}>■ Stop</button>
          )}
        </div>
      </div>
    </div>
  );
}
