import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { LogEvent, RunStream, StepEvent } from "./api";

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
  const endRef = useRef<HTMLDivElement>(null);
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

  useEffect(() => {
    endRef.current?.scrollIntoView({ block: "end" });
  }, [lines, text, thinking]);

  return (
    <div className="live">
      <div className="live-head">
        <span className="live-dot" />
        <strong>{current ?? "starting…"}</strong>
        {iteration > 0 && <span className="muted">iteration {iteration}</span>}
      </div>
      <div className="live-body">
        {lines.map((l, i) => (
          <div key={i} className="live-line">{l}</div>
        ))}
        {thinking && <div className="live-think">{thinking}</div>}
        {text && <div className="live-stream">{text}▌</div>}
        <div ref={endRef} />
      </div>
    </div>
  );
}
