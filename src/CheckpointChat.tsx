import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type ChatEvent, type ChatMessage, type ChatStatusEvent, type ChatStream } from "./api";

/** One transcript line, Claude-Code terminal style: colored ⏺ bullets for the
 *  agent's text/tool calls, ⎿ for results, a › prompt for what you typed. */
function TermLine({ msg }: { msg: ChatMessage }) {
  const tool = msg.meta_json ? (JSON.parse(msg.meta_json).tool as string | undefined) : undefined;
  if (msg.role === "user") {
    return (
      <div className="term-line term-user">
        <span className="term-caret">›</span>
        <span className="term-text">{msg.content}</span>
      </div>
    );
  }
  if (msg.role === "tool") {
    return (
      <div className="term-line term-tool">
        <span className="term-dot">⏺</span>
        <span className="term-text">
          <span className="term-tool-name">{tool ?? "tool"}</span>
          {msg.content && <span className="term-tool-arg">({msg.content})</span>}
        </span>
      </div>
    );
  }
  if (msg.role === "result") {
    return (
      <div className="term-line term-result">
        <span className="term-branch">⎿</span>
        <span className="term-text">{msg.content || "done"}</span>
      </div>
    );
  }
  if (msg.role === "error") {
    return (
      <div className="term-line term-error">
        <span className="term-dot">⏺</span>
        <span className="term-text">{msg.content}</span>
      </div>
    );
  }
  return (
    <div className="term-line term-assistant">
      <span className="term-dot">⏺</span>
      <span className="term-text">{msg.content}</span>
    </div>
  );
}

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
  onReviewChanges,
}: {
  sessionId: string;
  waitMessage?: string;
  onApproved: () => void;
  onReviewChanges?: () => void;
}) {
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [status, setStatus] = useState<"idle" | "running">("idle");
  const [input, setInput] = useState("");
  const [streamText, setStreamText] = useState("");
  const [streamThink, setStreamThink] = useState("");
  const [confirmStop, setConfirmStop] = useState(false);
  const [busy, setBusy] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);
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

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [messages, streamText, streamThink]);

  async function send() {
    const text = input.trim();
    if (!text || status === "running") return;
    setInput("");
    setMessages((m) => [
      ...m,
      { id: `u-${Date.now()}`, role: "user", content: text, meta_json: null, created_at: new Date().toISOString() },
    ]);
    try {
      await api.sendCheckpointMessage(sessionId, text);
    } catch {
      /* surfaced as an error event */
    }
  }

  async function approve() {
    if (status === "running" || busy) return;
    setBusy(true);
    try {
      await api.continueSession(sessionId, undefined, true);
      onApproved();
    } catch {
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
        <span className="spacer" />
        {onReviewChanges && (
          <button className="iconbtn" title="see what changed" onClick={onReviewChanges}>
            Review changes ↓
          </button>
        )}
      </div>

      <div className="ckpt-log term">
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
        <div ref={endRef} />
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
            <button onClick={send} disabled={!input.trim()}>Send</button>
          )}
        </div>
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
