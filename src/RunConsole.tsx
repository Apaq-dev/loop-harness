import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type LogEvent, type StepEvent, type StatusEvent } from "./api";
import { classifyLogLine, LOG_KIND_CLASS } from "./logfmt";

interface StepState {
  id: string;
  index: number;
  iteration: number;
  name: string;
  kind: string;
  status: string;
  exit_code: number | null;
}

const MAX_LINES = 1000;

/**
 * Live view of the most recent pipeline run. Reacts purely to backend events
 * (`run:status` / `run:step` / `run:log`); the Run button elsewhere just
 * triggers the run.
 */
export function RunConsole() {
  const [status, setStatus] = useState<string>("idle");
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [steps, setSteps] = useState<StepState[]>([]);
  const [lines, setLines] = useState<string[]>([]);
  const logRef = useRef<HTMLPreElement>(null);

  useEffect(() => {
    const unlisteners = [
      listen<StatusEvent>("run:status", (e) => {
        setStatus(e.payload.status);
        if (e.payload.status === "running") {
          setSessionId(e.payload.session_id);
          setSteps([]);
          setLines([]);
        }
      }),
      listen<StepEvent>("run:step", (e) => {
        const p = e.payload;
        setSteps((prev) => {
          const next = prev.slice();
          const i = next.findIndex((s) => s.id === p.step_run_id);
          const entry: StepState = {
            id: p.step_run_id,
            index: p.step_index,
            iteration: p.iteration,
            name: p.name,
            kind: p.kind,
            status: p.status,
            exit_code: p.exit_code,
          };
          if (i >= 0) next[i] = entry;
          else next.push(entry);
          return next;
        });
      }),
      listen<LogEvent>("run:log", (e) => {
        // Keep the raw line (stderr marked with "! ") so classifyLogLine can
        // colour it the same as every other log view. (#6)
        const prefix = e.payload.stream === "stderr" ? "! " : "";
        setLines((prev) => {
          const next = [...prev, prefix + e.payload.line];
          return next.length > MAX_LINES ? next.slice(next.length - MAX_LINES) : next;
        });
      }),
    ];
    return () => {
      unlisteners.forEach((u) => u.then((fn) => fn()));
    };
  }, []);

  useEffect(() => {
    logRef.current?.scrollTo({ top: logRef.current.scrollHeight });
  }, [lines]);

  return (
    <div className="runconsole">
      <div className="runhead">
        <strong>Run</strong>
        <span className={`runstatus runstatus-${status}`}>{status}</span>
        {status === "running" && (
          <>
            <span className="awake" title="Keeping the machine awake during this run">
              keep-awake
            </span>
            <button
              onClick={() => sessionId && api.stopSession(sessionId).catch(() => {})}
            >
              ■ Stop
            </button>
          </>
        )}
      </div>
      <div className="runsteps">
        {steps.map((s) => (
          <span key={s.id} className={`chip chip-${s.status}`} title={`${s.kind} · ${s.status}`}>
            {s.name}
            {s.iteration > 0 ? ` #${s.iteration}` : ""}
            {s.exit_code != null && s.status === "failed" ? ` (exit ${s.exit_code})` : ""}
          </span>
        ))}
      </div>
      <pre className="runlog" ref={logRef}>
        {lines.map((l, i) => {
          const c = classifyLogLine(l);
          return <span key={i} className={`ll ${LOG_KIND_CLASS[c.kind]}`}>{c.text}{"\n"}</span>;
        })}
      </pre>
    </div>
  );
}
