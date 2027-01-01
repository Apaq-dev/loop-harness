import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { LogEvent, RunStream, StepEvent } from "./api";
import { classifyLogLine, LOG_KIND_CLASS } from "./logfmt";
import { useStickToBottom } from "./useStickToBottom";

const MAX_LINES = 400;

/**
 * Real-time feed for a running pipeline session: the current step, the agent's
 * streaming reasoning/output (token deltas), and completed log lines.
 */
export function LiveActivity({ sessionId }: { sessionId: string }) {
  const [current, setCurrent] = useState<string | null>(null);
  const [iteration, setIteration] = useState(0);
  const [lines, setLines] = useState<string[]>([]);
  const [text, setText] = useState(""); // streaming assistant text
  const [thinking, setThinking] = useState(""); // streaming reasoning
  const [detailed, setDetailed] = useState(() => localStorage.getItem("lh_log_detail") !== "0");
  const sidRef = useRef(sessionId);
  sidRef.current = sessionId;

  useEffect(() => {
    const subs = [
      listen<StepEvent>("run:step", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (e.payload.status === "running") {
          setCurrent(e.payload.name);
          setIteration(e.payload.iteration);
          setText("");
          setThinking("");
          // (#7) Segment the transcript with a header so scrollback is readable.
          const it = e.payload.iteration > 0 ? ` · iteration ${e.payload.iteration}` : "";
          setLines((l) => {
            const next = [...l, `── ${e.payload.name}${it} ──`];
            return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
          });
        }
      }),
      listen<LogEvent>("run:log", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        // A completed message/tool/result line — the in-flight stream is now final.
        setText("");
        setThinking("");
        const prefix = e.payload.stream === "stderr" ? "! " : "";
        setLines((l) => {
          const next = [...l, prefix + e.payload.line];
          return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
        });
      }),
      listen<RunStream>("run:stream", (e) => {
        if (e.payload.session_id !== sidRef.current) return;
        if (e.payload.kind === "thinking") setThinking((t) => t + e.payload.delta);
        else setText((t) => t + e.payload.delta);
      }),
    ];
    return () => subs.forEach((s) => s.then((f) => f()));
  }, []);

  function toggleDetail() {
    setDetailed((d) => {
      localStorage.setItem("lh_log_detail", d ? "0" : "1");
      return !d;
    });
  }

  // Split each emitted entry into physical lines, classify, and (in compact
  // mode) drop the verbose tool-result detail. (#35)
  const rendered = useMemo(() => {
    const out: { text: string; cls: string }[] = [];
    for (const entry of lines) {
      for (const raw of entry.split("\n")) {
        const c = classifyLogLine(raw);
        if (!detailed && c.detail) continue;
        out.push({ text: c.text, cls: LOG_KIND_CLASS[c.kind] });
      }
    }
    return out;
  }, [lines, detailed]);

  const { ref: bodyRef, atBottom, onScroll, jump } = useStickToBottom<HTMLDivElement>([rendered, text, thinking]);

  return (
    <div className="live">
      <div className="live-head">
        <span className="live-dot" />
        <strong>{current ?? "starting…"}</strong>
        {iteration > 0 && <span className="muted">iteration {iteration}</span>}
        <span className="spacer" style={{ flex: 1 }} />
        <button className="iconbtn" title={detailed ? "Hide tool-result detail" : "Show tool-result detail"} onClick={toggleDetail}>
          {detailed ? "Compact" : "Detailed"}
        </button>
      </div>
      <div className="live-body" ref={bodyRef} onScroll={onScroll}>
        {rendered.map((l, i) => (
          <div key={i} className={`live-line ${l.cls}`}>{l.text}</div>
        ))}
        {thinking && <div className="live-think">{thinking}</div>}
        {text && <div className="live-stream">{text}▌</div>}
        {!atBottom && (
          <button className="jump-latest" onClick={jump} title="scroll to newest">⌄ jump to latest</button>
        )}
      </div>
    </div>
  );
}
