//! YAML recipe format (phases → steps) + mapping to the run engine.
//!
//! This is the format a third-party agent edits (see RECIPE_DOC). Each phase
//! becomes a loop container: a `loop:` phase repeats until its gate passes (up
//! to `max`); a plain phase runs its steps once. Steps are prompt-first — an
//! agent step is just `{ role, prompt }`; a gate is `{ gate: <command> }`.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::model::{
    AgentRole, AgentStep, CommandStep, GateSource, GateStep, LoopStep, MrGate, PermissionMode,
    PipelineDefinition, ShellKind, Step, StepKind, SuccessCriteria, Termination, WaitStep,
};

#[derive(Deserialize)]
struct RecipeYaml {
    name: String,
    #[serde(default)]
    working_dir: Option<String>,
    /// Git ref to branch the session worktree from (e.g. `origin/main`). (#19)
    #[serde(default)]
    base_ref: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    test: Option<String>,
    /// Default shell for command gates that don't set their own (#10).
    #[serde(default)]
    shell: Option<String>,
    #[serde(default)]
    roles: Vec<RoleYaml>,
    #[serde(default)]
    phases: Vec<PhaseYaml>,
}

#[derive(Deserialize)]
struct RoleYaml {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    system: Option<String>,
    #[serde(default)]
    model: Option<String>,
    /// Reasoning effort passed to `claude --effort` (low/medium/high).
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    permission: Option<String>,
    /// Tools this role may use without prompting (e.g. `Bash`, `mcp__gitlab`).
    /// Needed for MCP/other tools in these headless runs, which can't answer a
    /// permission prompt. MCP servers themselves come from your Claude settings.
    #[serde(default)]
    allow: Vec<String>,
    /// Tools this role may NOT use, even if otherwise allowed (e.g. keep a role
    /// with `Bash` from `git push`).
    #[serde(default)]
    disallow: Vec<String>,
    /// MCP servers (by name) to start for this role. Omitted = inherit all of the
    /// user's Claude MCP config; `[]` = none; a list = only those (strict). (#28)
    #[serde(default)]
    mcp: Option<Vec<String>>,
    /// MCP servers that must be connected or the step aborts at startup. (#28)
    #[serde(default)]
    mcp_required: Option<Vec<String>>,
}

/// Map a shell name to a `ShellKind` (none = leave to the per-OS default).
fn parse_shell(s: Option<&str>) -> Option<ShellKind> {
    match s.map(|x| x.trim().to_lowercase()).as_deref() {
        Some("bash") => Some(ShellKind::Bash),
        Some("sh") => Some(ShellKind::Sh),
        Some("cmd") => Some(ShellKind::Cmd),
        Some("powershell") | Some("pwsh") => Some(ShellKind::PowerShell),
        Some("auto") => Some(ShellKind::Auto),
        _ => None,
    }
}

#[derive(Deserialize)]
struct PhaseYaml {
    name: String,
    #[serde(default)]
    steps: Vec<StepYaml>,
    #[serde(rename = "loop", default)]
    loop_cfg: Option<LoopYaml>,
}

#[derive(Deserialize)]
struct LoopYaml {
    #[serde(default)]
    max: Option<u32>,
    #[serde(default)]
    feedback: Option<String>,
    /// Budget caps that also end the loop (guard against runaway cost/time).
    #[serde(default)]
    cost: Option<f64>,
    #[serde(default)]
    tokens: Option<u64>,
    #[serde(default)]
    timeout: Option<u64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StepYaml {
    /// External gate: poll a GitLab MR until its pipeline resolves. Use inside a
    /// `loop:` phase with an agent step that fixes + pushes to babysit an MR.
    MrGate {
        gitlab_mr: String, // project path (or {{var}})
        mr: String,        // MR iid (or {{mr_iid}})
        #[serde(default)]
        poll: Option<u64>,
        #[serde(default)]
        timeout: Option<u64>,
        #[serde(default)]
        require_threads: Option<bool>,
        #[serde(default)]
        manual_ok: Option<bool>,
        #[serde(default)]
        name: Option<String>,
    },
    Gate {
        gate: String,
        #[serde(default)]
        shell: Option<String>,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default)]
        name: Option<String>,
    },
    Wait {
        wait: String,
        #[serde(default)]
        name: Option<String>,
    },
    Agent {
        role: String,
        prompt: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        add_dirs: Vec<String>,
        #[serde(default)]
        name: Option<String>,
    },
}

fn permission(s: Option<&str>) -> PermissionMode {
    match s {
        Some("plan") => PermissionMode::Plan,
        Some("default") => PermissionMode::Default,
        Some("bypassPermissions") => PermissionMode::BypassPermissions,
        _ => PermissionMode::AcceptEdits,
    }
}

fn default_roles() -> Vec<AgentRole> {
    let mk = |id: &str, name: &str, sys: &str, perm: PermissionMode| AgentRole {
        id: id.into(),
        name: name.into(),
        system_prompt: Some(sys.into()),
        model: None,
        effort: None,
        allowed_tools: vec![],
        disallowed_tools: vec![],
        permission_mode: Some(perm),
        mcp: None,
        mcp_required: None,
    };
    vec![
        mk("planner", "Planner", "You are a planning expert. Be concrete and concise. Do not write code.", PermissionMode::Plan),
        mk("coder", "Coder", "You are a careful engineer. Make the smallest correct change that matches the surrounding code.", PermissionMode::AcceptEdits),
        mk("reviewer", "Reviewer", "You are a meticulous reviewer. Make minimal, behavior-preserving edits for the given concern only.", PermissionMode::AcceptEdits),
    ]
}

/// Parse a YAML recipe into a runnable pipeline definition.
pub fn parse(yaml: &str) -> Result<PipelineDefinition, String> {
    let r: RecipeYaml = serde_yaml::from_str(yaml).map_err(|e| e.to_string())?;
    let test = r
        .test
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "echo 'set a test command' && false".into());

    let roles = if r.roles.is_empty() {
        default_roles()
    } else {
        r.roles
            .iter()
            .map(|ry| AgentRole {
                id: ry.id.clone(),
                name: ry.name.clone().unwrap_or_else(|| ry.id.clone()),
                system_prompt: ry.system.clone(),
                model: ry.model.clone(),
                effort: ry.effort.clone(),
                allowed_tools: ry.allow.clone(),
                disallowed_tools: ry.disallow.clone(),
                // None when the recipe omits `permission:` so a matching expert
                // (or the engine default) can fill it. (#20)
                permission_mode: ry.permission.as_deref().map(|p| permission(Some(p))),
                mcp: ry.mcp.clone(),
                mcp_required: ry.mcp_required.clone(),
            })
            .collect()
    };

    let default_shell = parse_shell(r.shell.as_deref()).unwrap_or(ShellKind::Auto);

    let mut steps = Vec::new();
    for (pi, phase) in r.phases.iter().enumerate() {
        let mut children = Vec::new();
        let mut last_gate: Option<String> = None;
        for (si, st) in phase.steps.iter().enumerate() {
            let id = format!("p{pi}s{si}");
            match st {
                StepYaml::Agent { role, prompt, cwd, add_dirs, name } => children.push(Step {
                    id,
                    name: name.clone().unwrap_or_else(|| format!("{role} step")),
                    kind: StepKind::Agent(AgentStep {
                        role_id: role.clone(),
                        prompt: prompt.clone(),
                        cwd: cwd.clone(),
                        add_dirs: add_dirs.clone(),
                    }),
                }),
                StepYaml::Wait { wait, name } => children.push(Step {
                    id,
                    name: name.clone().unwrap_or_else(|| "checkpoint".into()),
                    kind: StepKind::Wait(WaitStep {
                        message: Some(wait.clone()),
                    }),
                }),
                StepYaml::MrGate { gitlab_mr, mr, poll, timeout, require_threads, manual_ok, name } => {
                    last_gate = Some(id.clone());
                    children.push(Step {
                        id,
                        name: name.clone().unwrap_or_else(|| "MR gate".into()),
                        kind: StepKind::Gate(GateStep {
                            source: GateSource::GitlabMr(MrGate {
                                project: gitlab_mr.clone(),
                                mr_iid: mr.clone(),
                                poll_secs: poll.unwrap_or(15),
                                timeout_secs: timeout.unwrap_or(1800),
                                require_threads_resolved: require_threads.unwrap_or(true),
                                manual_ok: manual_ok.unwrap_or(false),
                            }),
                        }),
                    });
                }
                StepYaml::Gate { gate, shell, cwd, env, name } => {
                    let cmd = if gate.trim().is_empty() || gate.trim() == "tests" {
                        test.clone()
                    } else {
                        gate.clone()
                    };
                    last_gate = Some(id.clone());
                    children.push(Step {
                        id,
                        name: name.clone().unwrap_or_else(|| "gate".into()),
                        kind: StepKind::Gate(GateStep {
                            source: GateSource::Command(CommandStep {
                                command: cmd,
                                shell: parse_shell(shell.as_deref()).unwrap_or_else(|| default_shell.clone()),
                                cwd: cwd.clone(),
                                env: env.clone(),
                                success: SuccessCriteria::ExitZero,
                            }),
                        }),
                    });
                }
            }
        }

        // Every phase is a loop container: looped phases retry on their gate;
        // plain phases run once (max 1, no gate).
        let (max, gate_id, feedback, cost, tokens, timeout) = match &phase.loop_cfg {
            Some(l) => (l.max.unwrap_or(10), last_gate, l.feedback.clone(), l.cost, l.tokens, l.timeout),
            None => (1, None, None, None, None, None),
        };
        steps.push(Step {
            id: format!("phase{pi}"),
            name: phase.name.clone(),
            kind: StepKind::Loop(LoopStep {
                steps: children,
                gate_step_id: gate_id,
                termination: Termination {
                    max_iterations: Some(max),
                    time_budget_secs: timeout,
                    cost_budget_usd: cost,
                    token_budget: tokens,
                },
                feedback_prompt: feedback,
            }),
        });
    }

    let def = PipelineDefinition {
        name: r.name,
        working_dir: r.working_dir,
        base_ref: r.base_ref,
        env: Default::default(),
        default_model: r.model,
        roles,
        steps,
    };
    def.validate()?;
    Ok(def)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
name: Implement an issue
working_dir: /repo
test: npm test
phases:
  - name: Plan
    steps:
      - role: planner
        prompt: |
          Restate {{task}} as acceptance criteria.
  - name: Implement
    loop: { max: 8, feedback: "tests failed: {{gate_output}}" }
    steps:
      - role: coder
        prompt: Implement the plan.
      - gate: tests
"#;

    #[test]
    fn parses_phases_into_loops() {
        let def = parse(SAMPLE).unwrap();
        assert_eq!(def.name, "Implement an issue");
        assert_eq!(def.default_model, None);
        assert_eq!(def.roles.len(), 3); // defaulted
        assert_eq!(def.steps.len(), 2); // two phases

        // Plan phase: run-once loop (max 1, no gate).
        let StepKind::Loop(plan) = &def.steps[0].kind else { panic!() };
        assert_eq!(plan.termination.max_iterations, Some(1));
        assert!(plan.gate_step_id.is_none());

        // Implement phase: looped, gate = the tests gate, test cmd substituted.
        let StepKind::Loop(imp) = &def.steps[1].kind else { panic!() };
        assert_eq!(imp.termination.max_iterations, Some(8));
        assert!(imp.gate_step_id.is_some());
        let json = serde_json::to_string(&def).unwrap();
        assert!(json.contains("npm test"));
    }

    #[test]
    fn parses_mr_gate_phase() {
        let yaml = r#"
name: Babysit MR
roles:
  - id: coder
    system: fix it
phases:
  - name: Watch
    loop: { max: 20 }
    steps:
      - role: coder
        prompt: Check out {{mr_branch}} and fix CI + review comments, then push.
      - gitlab_mr: "{{project}}"
        mr: "{{mr_iid}}"
        poll: 20
        timeout: 2400
"#;
        let def = parse(yaml).unwrap();
        let StepKind::Loop(watch) = &def.steps[0].kind else { panic!() };
        assert!(watch.gate_step_id.is_some());
        let gate = watch.steps.iter().find(|s| Some(&s.id) == watch.gate_step_id.as_ref()).unwrap();
        let StepKind::Gate(GateStep { source: GateSource::GitlabMr(m) }) = &gate.kind else {
            panic!("expected an MR gate")
        };
        assert_eq!(m.mr_iid, "{{mr_iid}}");
        assert_eq!(m.poll_secs, 20);
        assert_eq!(m.timeout_secs, 2400);
        assert!(m.require_threads_resolved); // defaulted
    }

    #[test]
    fn loop_budget_caps_parse() {
        let yaml = r#"
name: Capped
test: make test
phases:
  - name: Implement
    loop: { max: 6, cost: 8.0, tokens: 500000, timeout: 1800 }
    steps:
      - role: coder
        prompt: go
      - gate: tests
"#;
        let def = parse(yaml).unwrap();
        let StepKind::Loop(l) = &def.steps[0].kind else { panic!() };
        assert_eq!(l.termination.max_iterations, Some(6));
        assert_eq!(l.termination.cost_budget_usd, Some(8.0));
        assert_eq!(l.termination.token_budget, Some(500000));
        assert_eq!(l.termination.time_budget_secs, Some(1800));
    }

    #[test]
    fn maps_extended_role_and_gate_fields() {
        let yaml = r#"
name: Ext
shell: bash
roles:
  - id: coder
    effort: high
    allow: [Bash]
    disallow: [Bash(git push:*)]
phases:
  - name: Go
    steps:
      - role: coder
        prompt: do {{task}}
        add_dirs: [/tmp/out]
      - gate: echo hi
        shell: bash
      - gitlab_mr: g/r
        mr: "5"
        manual_ok: true
"#;
        let def = parse(yaml).unwrap();
        let role = &def.roles[0];
        assert_eq!(role.effort.as_deref(), Some("high"));
        assert_eq!(role.disallowed_tools, vec!["Bash(git push:*)"]);
        let StepKind::Loop(go) = &def.steps[0].kind else { panic!() };
        // agent add_dirs
        let StepKind::Agent(a) = &go.steps[0].kind else { panic!() };
        assert_eq!(a.add_dirs, vec!["/tmp/out"]);
        // gate inherits recipe default shell = bash
        let StepKind::Gate(GateStep { source: GateSource::Command(c) }) = &go.steps[1].kind else { panic!() };
        assert_eq!(c.shell, ShellKind::Bash);
        // mr gate manual_ok
        let StepKind::Gate(GateStep { source: GateSource::GitlabMr(m) }) = &go.steps[2].kind else { panic!() };
        assert!(m.manual_ok);
    }

    #[test]
    fn rejects_unknown_role() {
        let bad = "name: x\nphases:\n  - name: P\n    steps:\n      - role: ghost\n        prompt: hi\n";
        // ghost isn't among default roles -> validation fails.
        assert!(parse(bad).is_err());
    }
}
