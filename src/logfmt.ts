// Shared classification for a step-log line so the live feed and the stored
// log colour tool calls, results and errors the same way, and so a compact
// view can hide verbose tool-result detail. (#35)
//
// Lines are emitted by the backend as `[kind] text`, where a tool result's
// text is one or more `↳ …` lines (errors as `[error] ↳ …`). Agent reasoning
// and tool calls (`⚙ Bash: …`) carry no `↳` prefix.

export type LogKind = "err" | "detail" | "muted" | "plain";

export interface LogLine {
  text: string;
  kind: LogKind;
  /** Verbose tool-result output — hidden in compact mode. */
  detail: boolean;
}

export function classifyLogLine(line: string): LogLine {
  if (line.startsWith("! ") || line.startsWith("[error]")) {
    return { text: line, kind: "err", detail: false };
  }
  if (line.startsWith("[result]") || line.startsWith("↳")) {
    return { text: line, kind: "detail", detail: true };
  }
  if (line.startsWith("[mcp]")) {
    return { text: line, kind: "muted", detail: false };
  }
  return { text: line, kind: "plain", detail: false };
}

export const LOG_KIND_CLASS: Record<LogKind, string> = {
  err: "ll-err",
  detail: "ll-detail",
  muted: "ll-muted",
  plain: "",
};
