// TypeScript mirror of the Rust pipeline model (src-tauri/src/model.rs).
// JSON uses snake_case field names (serde default) and tagged enums.

export type PermissionMode =
  | "default"
  | "acceptEdits"
  | "plan"
  | "bypassPermissions";

export type ShellKind = "auto" | "sh" | "bash" | "cmd" | "power_shell";

export type SuccessCriteria =
  | { match: "exit_zero" }
  | { match: "exit_code"; code: number }
  | { match: "stdout_matches"; pattern: string }
  | { match: "stdout_not_matches"; pattern: string };

export interface CommandStep {
  command: string;
  shell: ShellKind;
  cwd?: string | null;
  env: Record<string, string>;
  success: SuccessCriteria;
}

export interface AgentStep {
  role_id: string;
  prompt: string;
  cwd?: string | null;
  add_dirs: string[];
}

export interface MrGate {
  project: string;
  mr_iid: string;
  poll_secs: number;
  timeout_secs: number;
  require_threads_resolved: boolean;
}

export type GateSource =
  | ({ source: "command" } & CommandStep)
  | ({ source: "gitlab_mr" } & MrGate);

export interface GateStep {
  source: GateSource;
}

export interface Termination {
  max_iterations?: number | null;
  time_budget_secs?: number | null;
  cost_budget_usd?: number | null;
  token_budget?: number | null;
}

export interface LoopStep {
  steps: Step[];
  gate_step_id?: string | null;
  termination: Termination;
  feedback_prompt?: string | null;
}

export interface ParallelStep {
  steps: Step[];
}

export interface WaitStep {
  message?: string | null;
}

export type StepKind =
  | ({ type: "command" } & CommandStep)
  | ({ type: "agent" } & AgentStep)
  | ({ type: "gate" } & GateStep)
  | ({ type: "loop" } & LoopStep)
  | ({ type: "parallel" } & ParallelStep)
  | ({ type: "wait" } & WaitStep);

export interface Step {
  id: string;
  name: string;
  kind: StepKind;
}

export interface AgentRole {
  id: string;
  name: string;
  system_prompt?: string | null;
  model?: string | null;
  effort?: string | null;
  allowed_tools: string[];
  disallowed_tools: string[];
  permission_mode: PermissionMode;
}

export interface PipelineDefinition {
  name: string;
  working_dir?: string | null;
  env: Record<string, string>;
  default_model?: string | null;
  roles: AgentRole[];
  steps: Step[];
}

export interface Pipeline {
  id: string;
  definition: PipelineDefinition;
  created_at: string;
  updated_at: string;
}

export interface PipelineSummary {
  id: string;
  name: string;
  step_count: number;
  updated_at: string;
  repo_id?: string | null;
}

// ---- Factory helpers for the editor ----

let counter = 0;
export function localId(prefix: string): string {
  counter += 1;
  return `${prefix}-${Date.now().toString(36)}-${counter}`;
}

export function emptyDefinition(): PipelineDefinition {
  return {
    name: "New pipeline",
    working_dir: null,
    env: {},
    default_model: null,
    roles: [],
    steps: [],
  };
}

export function newRole(): AgentRole {
  return {
    id: localId("role"),
    name: "expert",
    system_prompt: null,
    model: null,
    effort: null,
    allowed_tools: [],
    disallowed_tools: [],
    permission_mode: "acceptEdits",
  };
}

export function newStep(type: StepKind["type"], roleId?: string): Step {
  const base = { id: localId("step"), name: `${type} step` };
  switch (type) {
    case "command":
      return {
        ...base,
        kind: { type, command: "", shell: "auto", cwd: null, env: {}, success: { match: "exit_zero" } },
      };
    case "agent":
      return {
        ...base,
        kind: { type, role_id: roleId ?? "", prompt: "", cwd: null, add_dirs: [] },
      };
    case "gate":
      return {
        ...base,
        kind: {
          type,
          source: { source: "command", command: "", shell: "auto", cwd: null, env: {}, success: { match: "exit_zero" } },
        },
      };
    case "loop":
      return {
        ...base,
        kind: { type, steps: [], gate_step_id: null, termination: { max_iterations: 10 }, feedback_prompt: null },
      };
    case "parallel":
      return { ...base, kind: { type, steps: [] } };
    case "wait":
      return { ...base, kind: { type, message: "" } };
  }
}
