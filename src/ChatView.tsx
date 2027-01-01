import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type ChatConfig, type ChatEvent, type ChatMessage, type ChatStatusEvent, type ChatStream } from "./api";
import { WorktreeBar } from "./WorktreeBar";

interface Props {
  sessionId: string | null; // null = compose a new session
  onCreated: (id: string) => void;
  onClose: () => void;
}

export function ChatView({ sessionId, onCreated, onClose }: Props) {
  const [sid, setSid] = useState<string | null>(sessionId);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [status, setStatus] = useState<string>("idle");
  const [input, setInput] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [streamText, setStreamText] = useState("");
  const [streamThink, setStreamThink] = useState("");
  const [wtPath, setWtPath] = useState<string | null>(null);
  const [wtBranch, setWtBranch] = useState<string | null>(null);
  const [cfgModel, setCfgModel] = useState("");
  const [cfgWorktree, setCfgWorktree] = useState(true);
  const [cfgPerm, setCfgPerm] = useState("acceptEdits");

  const endRef = useRef<HTMLDivElement>(null);
  const sidRef = useRef<string | null>(sid);
  sidRef.current = sid;

  useEffect(() => {
    if (sid) {
      api.getChat(sid).then((d) => {
        setMessages(d.messages);
        setStatus(d.status);
        setWtPath(d.config.working_dir ?? null);
        setWtBranch(d.branch);
      }).catch((e) => setError(String(e)));
    }
    const subs = [
      listen<ChatStream>("chat:stream", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (e.payload.kind === "thinking") setStreamThink((t) => t + e.payload.delta);
        else setStreamText((t) => t + e.payload.delta);
      }),
      listen<ChatEvent>("chat:event", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (!e.payload.text && !e.payload.tool) return; // skip the echo ping
        // A full message landed — clear the in-flight stream.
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
        if (e.payload.session_id === sidRef.current) setStatus(e.payload.status);
      }),
    ];
    return () => subs.forEach((s) => s.then((f) => f()));
  }, [sid]);

  useEffect(() => {
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages, streamText, streamThink]);

  async function send() {
    const text = input.trim();
    if (!text || status === "running") return;
    setError(null);
    setInput("");
    try {
      let id = sid;
      if (!id) {
        const config: ChatConfig = {
          name: text.slice(0, 60),
          checkout_dir: null, // uses the repo configured in Settings
          working_dir: null,
          worktree: cfgWorktree,
          model: cfgModel.trim() || null,
          permission_mode: cfgPerm,
          system_prompt: null,
          allowed_tools: [],
        };
        id = await api.createChatSession(config);
        setSid(id);
        onCreated(id);
      }
      // Optimistically show the user message.
      setMessages((m) => [
        ...m,
        { id: `u-${Date.now()}`, role: "user", content: text, meta_json: null, created_at: new Date().toISOString() },
      ]);
      await api.sendChatMessage(id, text);
    } catch (e) {
      setError(String(e));
    }
  }

  function onKey(e: React.KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      send();
    }
  }

  return (
    <div className="chat">
      <div className="chat-head">
        <button className="iconbtn" onClick={onClose}>← Sessions</button>
        <strong className="grow">{sid ? messages.find((m) => m.role === "user")?.content.slice(0, 60) ?? "Chat" : "New session"}</strong>
        <span className={`runstatus runstatus-${status === "running" ? "running" : "completed"}`}>
          {status === "running" ? "working…" : "idle"}
        </span>
      </div>
      {sid && <WorktreeBar path={wtPath} branch={wtBranch} />}

      {!sid && (
        <div className="chat-config">
          <span className="muted">Runs against your configured repo (set it in Settings).</span>
          <div className="row" style={{ gap: 10, flexWrap: "wrap", marginTop: 6 }}>
            <label className="inline">
              model
              <select value={cfgModel} onChange={(e) => setCfgModel(e.target.value)}>
                <option value="">default</option>
                <option value="sonnet">sonnet</option>
                <option value="opus">opus</option>
                <option value="haiku">haiku</option>
              </select>
            </label>
            <label className="inline">
              permission
              <select value={cfgPerm} onChange={(e) => setCfgPerm(e.target.value)}>
                <option value="acceptEdits">acceptEdits</option>
                <option value="default">default</option>
                <option value="plan">plan</option>
                <option value="bypassPermissions">bypassPermissions</option>
              </select>
            </label>
            <label className="inline">
              <input type="checkbox" checked={cfgWorktree} onChange={(e) => setCfgWorktree(e.target.checked)} />
              isolate in a worktree
            </label>
          </div>
        </div>
      )}

      <div className="chat-log">
        {messages.length === 0 && (
          <div className="placeholder">Type a message to start the session.</div>
        )}
        {messages.map((m) => (
          <ChatBubble key={m.id} msg={m} />
        ))}
        {streamThink && <div className="bubble-think">{streamThink}</div>}
        {streamText && (
          <div className="bubble bubble-assistant">
            <div className="bubble-body">{streamText}▌</div>
          </div>
        )}
        {status === "running" && !streamText && !streamThink && (
          <div className="chat-thinking">● working…</div>
        )}
        <div ref={endRef} />
      </div>

      {error && <div className="err" style={{ padding: "0 14px" }}>{error}</div>}

      <div className="chat-composer">
        <textarea
          value={input}
          placeholder={sid ? "Reply… (Enter to send, Shift+Enter for newline)" : "Describe the task… (Enter to send)"}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={onKey}
        />
        {status === "running" ? (
          <button onClick={() => sid && api.stopChat(sid).catch(() => {})} title="interrupt this turn">■ Stop</button>
        ) : (
          <button className="btn primary" onClick={send} disabled={!input.trim()}>Send</button>
        )}
      </div>
    </div>
  );
}

export function ChatBubble({ msg }: { msg: ChatMessage }) {
  const tool = msg.meta_json ? (JSON.parse(msg.meta_json).tool as string | undefined) : undefined;
  if (msg.role === "tool") {
    return (
      <div className="bubble-tool">
        <span className="badge">{tool}</span>
        <span className="mono">{msg.content}</span>
      </div>
    );
  }
  if (msg.role === "result") {
    return <div className="bubble-result">✓ {msg.content || "done"}</div>;
  }
  if (msg.role === "error") {
    return <div className="bubble-error">{msg.content}</div>;
  }
  return (
    <div className={`bubble bubble-${msg.role}`}>
      <div className="bubble-body">{msg.content}</div>
    </div>
  );
}
