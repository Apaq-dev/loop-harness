//! Serde data model for pipelines, steps, agent roles, gates, and loops.
//!
//! A `Pipeline` is the persisted record (id + timestamps + definition). The
//! editable content lives in `PipelineDefinition`, which is what the UI edits
//! and what gets stored as `definition_json` in SQLite. Everything here is
//! plain data; execution semantics live in the executor/loop engine (M3/M6).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Persisted pipeline record.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Pipeline {
    pub id: String,
    pub definition: PipelineDefinition,
    pub created_at: String,
    pub updated_at: String,
}

/// The editable content of a pipeline (the "recipe").
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PipelineDefinition {
    pub name: String,
    #[serde(default)]
    pub working_dir: Option<String>,
    /// Git ref the session's worktree is branched from (e.g. `origin/main`),
    /// fetched first. Defaults to the base repo's current HEAD. (#19)
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub default_model: Option<String>,
    /// Named agent "experts" referenced by agent steps.
    #[serde(default)]
    pub roles: Vec<AgentRole>,
    /// Ordered steps (may contain nested loops).
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// A named agent persona. An agent step references one of these by `id`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AgentRole {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// Effort level passed to `claude --effort` (e.g. "low"/"medium"/"high").
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    /// MCP servers (by name) this role may use. `None` = inherit the user's full
    /// Claude MCP config (default). `Some(list)` = start only those (strict mode);
    /// `Some([])` = no MCP servers. Cuts memory/startup/context per step. (#28)
    #[serde(default)]
    pub mcp: Option<Vec<String>>,
    /// MCP servers that MUST be connected: the step aborts at startup if any is
    /// missing or failed, instead of the agent discovering it mid-run. (#28)
    #[serde(default)]
    pub mcp_required: Option<Vec<String>>,
    /// `None` = not set by the recipe → inherits a matching expert's permission,
    /// else the engine default (`acceptEdits`). (#20)
    #[serde(default)]
    pub permission_mode: Option<PermissionMode>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    Default,
    #[default]
    AcceptEdits,
    Plan,
    /// Full autonomy — surfaced in the UI only behind an explicit warned toggle.
    BypassPermissions,
}

/// A single step. `kind` carries the step-type-specific payload.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Step {
    pub id: String,
    pub name: String,
    pub kind: StepKind,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StepKind {
    Command(CommandStep),
    Agent(AgentStep),
    Gate(GateStep),
    Loop(LoopStep),
    Parallel(ParallelStep),
    /// Human checkpoint: the run pauses (session status `waiting`) until the dev
    /// continues, optionally providing steering text (available as `{{guidance}}`).
    Wait(WaitStep),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WaitStep {
    #[serde(default)]
    pub message: Option<String>,
}

/// Run child steps concurrently (fan-out of multiple experts). Passes when all
/// children pass. Children run in the same working dir, so concurrent agent
/// edits should use worktree isolation (E2) to avoid collisions.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ParallelStep {
    pub steps: Vec<Step>,
}

/// Run a shell command; pass/fail determined by `success`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CommandStep {
    pub command: String,
    #[serde(default)]
    pub shell: ShellKind,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub success: SuccessCriteria,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ShellKind {
    /// Pick per-OS: `cmd /C` on Windows, `sh -c` elsewhere.
    #[default]
    Auto,
    Sh,
    Bash,
    Cmd,
    PowerShell,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(tag = "match", rename_all = "snake_case")]
pub enum SuccessCriteria {
    /// Pass when the process exits 0.
    #[default]
    ExitZero,
    /// Pass when the process exits with this exact code.
    ExitCode { code: i32 },
    /// Pass when stdout+stderr matches this regex.
    StdoutMatches { pattern: String },
    /// Pass when stdout+stderr does NOT match this regex.
    StdoutNotMatches { pattern: String },
}

/// Invoke an agent role with a prompt (may be a template, e.g. containing
/// `{{gate_output}}` for loop feedback).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AgentStep {
    pub role_id: String,
    pub prompt: String,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Extra directories to grant the agent (`claude --add-dir`).
    #[serde(default)]
    pub add_dirs: Vec<String>,
}

/// A pass/fail check. The source is pluggable; external sources (e.g. GitLab
/// MR pipeline status) are added in the integrations milestone (E3).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GateStep {
    pub source: GateSource,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum GateSource {
    /// Run a command; the gate passes when the command passes.
    Command(CommandStep),
    /// Poll a GitLab merge request; passes when its head pipeline is green (and,
    /// by default, all review threads are resolved). This is what lets MR
    /// "babysitting" compose inside a recipe: wrap it in a `loop` with an agent
    /// step that fixes + pushes, and the loop retries until the gate passes.
    GitlabMr(MrGate),
}

/// External gate backed by a GitLab MR. Blocks until the MR's head pipeline
/// reaches a terminal state (or `timeout_secs`), then passes iff it succeeded.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MrGate {
    /// Project path (e.g. `group/repo`) or a `{{var}}` template.
    pub project: String,
    /// MR internal id (iid); may be a `{{mr_iid}}` template.
    pub mr_iid: String,
    /// Seconds between status polls while the pipeline is still running.
    #[serde(default = "default_poll_secs")]
    pub poll_secs: u64,
    /// Max seconds to wait for the pipeline to reach a terminal state.
    #[serde(default = "default_mr_timeout")]
    pub timeout_secs: u64,
    /// Also require all resolvable review threads to be resolved.
    #[serde(default = "default_true")]
    pub require_threads_resolved: bool,
    /// Pass when the pipeline is `manual`/`blocked` (every automatic job
    /// succeeded, only an optional manual job remains) instead of failing. (#14)
    #[serde(default)]
    pub manual_ok: bool,
}

fn default_poll_secs() -> u64 {
    15
}
fn default_mr_timeout() -> u64 {
    1800
}
fn default_true() -> bool {
    true
}

/// Repeat child steps until the gate(s) pass or a termination condition trips.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoopStep {
    pub steps: Vec<Step>,
    /// The conventional/last gate child (by id) — informational (e.g. for the
    /// graph). The engine itself requires **every** child step to pass for the
    /// iteration to succeed, stopping at the first failure; it does not single
    /// out this one. (arch-M2)
    #[serde(default)]
    pub gate_step_id: Option<String>,
    #[serde(default)]
    pub termination: Termination,
    /// Template for the prompt fed to agent steps on iterations after the
    /// first (defaults applied by the loop engine if absent).
    #[serde(default)]
    pub feedback_prompt: Option<String>,
}

/// User-configurable loop termination. Any condition that trips ends the loop;
/// a gate pass always ends it successfully.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Termination {
    #[serde(default)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    pub time_budget_secs: Option<u64>,
    #[serde(default)]
    pub cost_budget_usd: Option<f64>,
    #[serde(default)]
    pub token_budget: Option<u64>,
}

impl Default for Termination {
    fn default() -> Self {
        // A sane guard so a misconfigured loop can't run forever.
        Termination {
            max_iterations: Some(10),
            time_budget_secs: None,
            cost_budget_usd: None,
            token_budget: None,
        }
    }
}

impl PipelineDefinition {
    /// Lightweight structural validation surfaced to the UI on save.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.trim().is_empty() {
            return Err("Pipeline name must not be empty".into());
        }
        let role_ids: Vec<&str> = self.roles.iter().map(|r| r.id.as_str()).collect();
        validate_steps(&self.steps, &role_ids)
    }
}

fn validate_steps(steps: &[Step], role_ids: &[&str]) -> Result<(), String> {
    for step in steps {
        match &step.kind {
            StepKind::Agent(a) => {
                if !role_ids.contains(&a.role_id.as_str()) {
                    return Err(format!(
                        "Step '{}' references unknown agent role '{}'",
                        step.name, a.role_id
                    ));
                }
            }
            StepKind::Loop(l) => {
                if let Some(gid) = &l.gate_step_id {
                    if !l.steps.iter().any(|s| &s.id == gid) {
                        return Err(format!(
                            "Loop '{}' gate references unknown child step '{}'",
                            step.name, gid
                        ));
                    }
                }
                validate_steps(&l.steps, role_ids)?;
            }
            StepKind::Parallel(p) => validate_steps(&p.steps, role_ids)?,
            StepKind::Gate(GateStep { source: GateSource::GitlabMr(m) }) => {
                if m.project.trim().is_empty() || m.mr_iid.trim().is_empty() {
                    return Err(format!(
                        "Step '{}' MR gate needs a project and mr_iid",
                        step.name
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}
