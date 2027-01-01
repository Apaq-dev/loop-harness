import type { ChatMessage } from "./api";

/**
 * One transcript line, Claude-Code terminal style: colored `⏺` bullets for the
 * agent's text and tool calls, `⎿` for results, a `›` prompt for what you typed.
 * Shared by the checkpoint console and the main chat so every transcript reads
 * the same. (#4/#6 polish)
 */
export function TermLine({ msg }: { msg: ChatMessage }) {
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
