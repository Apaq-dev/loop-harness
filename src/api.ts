import { invoke } from "@tauri-apps/api/core";
import type { Pipeline, PipelineDefinition, PipelineSummary } from "./types";

export const api = {
  listPipelines: (repoId?: string | null) =>
    invoke<PipelineSummary[]>("list_pipelines", { repoId: repoId ?? null }),
  getPipeline: (id: string) => invoke<Pipeline>("get_pipeline", { id }),
  createPipeline: (definition: PipelineDefinition, repoId?: string | null) =>
    invoke<Pipeline>("create_pipeline", { definition, repoId: repoId ?? null }),
  updatePipeline: (id: string, definition: PipelineDefinition) =>
    invoke<Pipeline>("update_pipeline", { id, definition }),
  deletePipeline: (id: string) => invoke<void>("delete_pipeline", { id }),
  runPipeline: (id: string, task?: string) =>
    invoke<string>("run_pipeline", { pipelineId: id, task: task ?? null }),
  createIssuePipeline: (name: string, workingDir: string | null, testCommand: string | null) =>
    invoke<Pipeline>("create_issue_pipeline", { name, workingDir, testCommand }),
  defaultRecipesDir: () => invoke<string>("default_recipes_dir"),
  exportPipeline: (id: string, dir: string | null) =>
    invoke<string>("export_pipeline", { id, dir }),
  importRecipes: (dir: string | null) =>
    invoke<ImportResult>("import_recipes", { dir }),
  scaffoldRecipes: (dir: string | null, repoId?: string | null) =>
    invoke<string>("scaffold_recipes", { dir, repoId: repoId ?? null }),
  stopSession: (id: string) => invoke<void>("stop_session", { sessionId: id }),
  continueSession: (id: string, guidance?: string, approved?: boolean) =>
    invoke<void>("continue_session", {
      sessionId: id,
      guidance: guidance ?? null,
      approved: approved ?? null,
    }),
  resumeSession: (id: string) => invoke<void>("resume_session", { sessionId: id }),
  steerSession: (id: string, text: string) => invoke<void>("steer_session", { sessionId: id, text }),
  rerunFrom: (id: string, stepIndex: number) => invoke<void>("rerun_from", { sessionId: id, stepIndex }),
  stopChat: (id: string) => invoke<void>("stop_chat", { sessionId: id }),
  listChatMessages: (id: string) => invoke<ChatMessage[]>("list_chat_messages", { sessionId: id }),
  sendCheckpointMessage: (id: string, message: string) =>
    invoke<void>("send_checkpoint_message", { sessionId: id, message }),
  launchBatch: (
    pipelineId: string,
    titles: string[],
    maxParallel: number,
    worktree: boolean
  ) => invoke<number>("launch_batch", { pipelineId, titles, maxParallel, worktree }),
  listSessions: () => invoke<SessionSummary[]>("list_sessions"),
  getSession: (id: string) => invoke<SessionDetail>("get_session", { id }),
  readStepLog: (stepRunId: string) =>
    invoke<string>("read_step_log", { stepRunId }),
  readArtifact: (artifactId: string) =>
    invoke<string>("read_artifact", { artifactId }),
  readArtifactB64: (artifactId: string) =>
    invoke<string>("read_artifact_b64", { artifactId }),
  checkClaude: () => invoke<ClaudeStatus>("check_claude"),
  gitlabStatus: () => invoke<GitlabStatus>("gitlab_status"),
  setGitlabToken: (host: string, token: string) =>
    invoke<void>("set_gitlab_token", { host, token }),
  clearGitlabToken: () => invoke<void>("clear_gitlab_token"),
  testGitlab: () => invoke<string>("test_gitlab"),
  listGitlabIssues: (project: string) =>
    invoke<GitlabIssue[]>("list_gitlab_issues", { project }),
  getMrStatus: (project: string, mrIid: number) =>
    invoke<MrStatus>("get_mr_status", { project, mrIid }),
  babysitMr: (
    project: string,
    mrIid: number,
    pipelineId: string,
    maxIterations: number,
    pollSecs: number
  ) =>
    invoke<void>("babysit_mr", { project, mrIid, pipelineId, maxIterations, pollSecs }),
  deleteSession: (id: string) => invoke<void>("delete_session", { id }),
  cleanupWorktree: (id: string) => invoke<void>("cleanup_worktree", { id }),
  pruneSession: (id: string) => invoke<number>("prune_session", { id }),
  renameSession: (id: string, title: string) =>
    invoke<void>("rename_session", { id, title }),
  globalKpis: () => invoke<GlobalKpis>("global_kpis"),
  checkUpdate: () => invoke<UpdateInfo | null>("check_update"),
  installUpdate: () => invoke<void>("install_update"),
  openInEditor: (path: string) => invoke<void>("open_in_editor", { path }),
  listRepos: () => invoke<Repo[]>("list_repos"),
  addRepo: (path: string, label?: string) =>
    invoke<Repo>("add_repo", { path, label: label ?? null }),
  renameRepo: (id: string, label: string) => invoke<void>("rename_repo", { id, label }),
  removeRepo: (id: string) => invoke<void>("remove_repo", { id }),
  createChatSession: (config: ChatConfig) =>
    invoke<string>("create_chat_session", { config }),
  getChat: (sessionId: string) => invoke<ChatDetail>("get_chat", { sessionId }),
  sendChatMessage: (sessionId: string, message: string) =>
    invoke<void>("send_chat_message", { sessionId, message }),
  listKnowledgeProjects: () => invoke<string[]>("list_knowledge_projects"),
  listExperts: (repoId?: string | null) =>
    invoke<Expert[]>("list_experts", { repoId: repoId ?? null }),
  saveExpert: (expert: Expert) => invoke<Expert>("save_expert", { expert }),
  deleteExpert: (id: string) => invoke<void>("delete_expert", { id }),
  expertMemoryKey: (id: string) => `expert:${id}`,
  companionGet: () => invoke<Companion>("companion_get"),
  trainStat: (stat: string) => invoke<Companion>("train_stat", { stat }),
  renameCompanion: (name: string) => invoke<void>("rename_companion", { name }),
  getSetting: (key: string) => invoke<string | null>("get_setting", { key }),
  setSetting: (key: string, value: string) =>
    invoke<void>("set_setting", { key, value }),
  listKnowledge: (projectId: string) =>
    invoke<KnowledgeEntry[]>("list_knowledge", { projectId }),
  addKnowledge: (projectId: string, kind: string, title: string, body: string, tags: string) =>
    invoke<KnowledgeEntry>("add_knowledge", { projectId, kind, title, body, tags }),
  deleteKnowledge: (id: string) => invoke<void>("delete_knowledge", { id }),
};

export interface Derived {
  uptime: number;
  compute: number;
  bandwidth: number;
  clock: number;
  crit: number;
  evasion: number;
  hardening: number;
  memory: number;
  power_rating: number;
}
export interface Companion {
  id: string;
  name: string;
  seed: number;
  archetype: string;
  revealed: boolean;
  stage: string;
  level: number;
  throughput: number;
  precision: number;
  insight: number;
  resilience: number;
  cycles: number;
  pixels: PixelArt;
  accent: string;
  derived: Derived;
}
export interface PixelArt {
  w: number;
  h: number;
  palette: string[];
  rows: number[][];
}

export interface Expert {
  id: string;
  /** The id a recipe role references to inherit this expert (unique per repo). */
  role_id: string;
  name: string;
  domain?: string | null;
  system_prompt?: string | null;
  model?: string | null;
  permission_mode: string;
  repo_id?: string | null;
  created_at: string;
}

export interface KnowledgeEntry {
  id: string;
  project_id: string;
  kind: string;
  title: string;
  body: string;
  tags: string;
  source_session_id: string | null;
  weight: number;
  created_at: string;
}

export interface GitlabStatus {
  configured: boolean;
  host: string | null;
}
export interface GitlabIssue {
  iid: number;
  title: string;
  web_url: string;
}
export interface MrStatus {
  source_branch: string;
  pipeline_status: string;
  unresolved_threads: number;
  web_url: string;
}

export interface ClaudeStatus {
  installed: boolean;
  version: string | null;
}

export interface ChatConfig {
  name: string;
  checkout_dir?: string | null;
  working_dir?: string | null;
  worktree: boolean;
  model?: string | null;
  permission_mode: string;
  system_prompt?: string | null;
  allowed_tools: string[];
}
export interface ChatMessage {
  id: string;
  role: string;
  content: string;
  meta_json: string | null;
  created_at: string;
}
export interface ChatDetail {
  id: string;
  status: string;
  config: ChatConfig;
  agent_session_id: string | null;
  branch: string | null;
  messages: ChatMessage[];
}
export interface ChatEvent {
  session_id: string;
  role: "assistant" | "tool" | "result" | "error";
  text: string;
  tool?: string;
}
export interface ChatStatusEvent {
  session_id: string;
  status: string;
}
export interface ChatStream {
  session_id: string;
  kind: "text" | "thinking";
  delta: string;
}
export interface RunStream {
  session_id: string;
  step_run_id: string;
  kind: "text" | "thinking";
  delta: string;
}

export interface ImportResult {
  pipelines: PipelineSummary[];
  imported: number;
  errors: string[];
}

export interface SessionSummary {
  id: string;
  pipeline_id: string | null;
  name: string;
  title: string | null;
  task: string | null;
  branch: string | null;
  repo_id: string | null;
  repo: string | null;
  kind: string;
  status: string;
  current_step: number | null;
  total_steps: number;
  current_step_name: string | null;
  run_count: number;
  started_at: string;
  ended_at: string | null;
  cost_usd: number;
  tokens: number;
}

export interface StepRunRecord {
  id: string;
  step_id: string | null;
  step_index: number;
  iteration: number;
  name: string;
  kind: string;
  status: string;
  exit_code: number | null;
  log_path: string | null;
  started_at: string;
  ended_at: string | null;
  cost_usd: number;
  tokens: number;
}

export interface ArtifactRecord {
  id: string;
  step_run_id: string | null;
  kind: string;
  path: string;
  meta_json: string | null;
}

export interface SessionDetail {
  id: string;
  pipeline_id: string | null;
  name: string;
  status: string;
  working_dir: string | null;
  branch: string | null;
  current_step: number | null;
  started_at: string;
  ended_at: string | null;
  cost_usd: number;
  tokens: number;
  snapshot: PipelineDefinition;
  step_runs: StepRunRecord[];
  artifacts: ArtifactRecord[];
}

export interface LogEvent {
  session_id: string;
  step_run_id: string;
  stream: "stdout" | "stderr" | "agent";
  line: string;
}
export interface StepEvent {
  session_id: string;
  step_run_id: string;
  step_index: number;
  iteration: number;
  name: string;
  kind: string;
  status: string;
  exit_code: number | null;
}
export interface StatusEvent {
  session_id: string;
  status: string;
}

export interface RecipeAgg {
  name: string;
  sessions: number;
  cost_usd: number;
}
export interface DaySpend {
  day: string;
  cost_usd: number;
}
export interface GlobalKpis {
  sessions: number;
  completed: number;
  failed: number;
  interrupted: number;
  running: number;
  cost_usd: number;
  tokens: number;
  gate_pass_rate: number | null;
  avg_duration_secs: number | null;
  by_recipe: RecipeAgg[];
  spend_by_day: DaySpend[];
}

export interface UpdateInfo {
  version: string;
  current: string;
  notes: string;
}

export interface Repo {
  id: string;
  path: string;
  label: string;
}
