//! Built-in pipeline templates. The "implement an issue" template is a loop
//! made of small, prompt-first steps (plan → implement → review lenses → wrap).
//! Each agent step is just a concise prompt; gates run the test command.

use crate::db::Db;
use crate::model::{
    AgentRole, AgentStep, CommandStep, GateSource, GateStep, LoopStep, PermissionMode, Pipeline,
    PipelineDefinition, ShellKind, Step, StepKind, SuccessCriteria, Termination, WaitStep,
};
use crate::pipeline;

fn role(id: &str, name: &str, system: &str, perm: PermissionMode) -> AgentRole {
    AgentRole {
        id: id.into(),
        name: name.into(),
        system_prompt: Some(system.into()),
        model: None,
        effort: None,
        allowed_tools: vec![],
        disallowed_tools: vec![],
        permission_mode: Some(perm),
        mcp: None,
        mcp_required: None,
    }
}

fn agent(id: &str, name: &str, role_id: &str, prompt: &str) -> Step {
    Step {
        id: id.into(),
        name: name.into(),
        kind: StepKind::Agent(AgentStep {
            role_id: role_id.into(),
            prompt: prompt.into(),
            cwd: None,
            add_dirs: vec![],
        }),
    }
}

fn gate(id: &str, name: &str, cmd: &str) -> Step {
    Step {
        id: id.into(),
        name: name.into(),
        kind: StepKind::Gate(GateStep {
            source: GateSource::Command(CommandStep {
                command: cmd.into(),
                shell: ShellKind::Auto,
                cwd: None,
                env: Default::default(),
                success: SuccessCriteria::ExitZero,
            }),
        }),
    }
}

/// A review "lens": refine for one concern, then re-run the tests (bounded).
fn review_lens(prefix: &str, name: &str, lens: &str, test_cmd: &str) -> Step {
    Step {
        id: prefix.into(),
        name: name.into(),
        kind: StepKind::Loop(LoopStep {
            steps: vec![
                agent(&format!("{prefix}_do"), name, "reviewer", lens),
                gate(&format!("{prefix}_gate"), "tests", test_cmd),
            ],
            gate_step_id: Some(format!("{prefix}_gate")),
            termination: Termination {
                max_iterations: Some(2),
                ..Default::default()
            },
            feedback_prompt: Some(
                "Tests failed after your change:\n{{gate_output}}\nFix it while keeping the refinement.".into(),
            ),
        }),
    }
}

pub fn issue_template(
    name: &str,
    working_dir: Option<String>,
    test_command: Option<String>,
) -> PipelineDefinition {
    let test = test_command
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "echo 'set your test command in the gate steps' && false".into());

    let roles = vec![
        role(
            "planner",
            "Planner",
            "You are a planning expert. Be concrete and concise. Do not write code.",
            PermissionMode::Plan,
        ),
        role(
            "coder",
            "Coder",
            "You are a careful engineer. Make the smallest correct change that matches the surrounding code.",
            PermissionMode::AcceptEdits,
        ),
        role(
            "reviewer",
            "Reviewer",
            "You are a meticulous reviewer. Make minimal, behavior-preserving edits for the given lens only.",
            PermissionMode::AcceptEdits,
        ),
    ];

    let implement = Step {
        id: "implement".into(),
        name: "Implement".into(),
        kind: StepKind::Loop(LoopStep {
            steps: vec![
                agent(
                    "impl_code",
                    "Write code",
                    "coder",
                    "Implement the plan for this issue: {{task}}. Make the smallest diff that satisfies it and follows existing patterns.",
                ),
                gate("impl_gate", "tests", &test),
            ],
            gate_step_id: Some("impl_gate".into()),
            termination: Termination {
                max_iterations: Some(8),
                ..Default::default()
            },
            feedback_prompt: Some("The tests did not pass:\n{{gate_output}}\nFix the implementation.".into()),
        }),
    };

    let steps = vec![
        agent("plan_restate", "Restate issue", "planner", "Restate this issue as 3–5 acceptance criteria: {{task}}"),
        agent("plan_map", "Map the code", "planner", "List the files/functions involved and the existing patterns to follow. No code."),
        agent("plan_draft", "Draft plan", "planner", "Write a concise, ordered implementation plan and note risks. No code."),
        Step {
            id: "approve".into(),
            name: "Approve plan".into(),
            kind: StepKind::Wait(WaitStep {
                message: Some("Review the plan above. Edit files or type guidance, then continue.".into()),
            }),
        },
        implement,
        review_lens("rev_style", "Review: code style", "Review ONLY for code style: naming, formatting, and idioms consistent with the surrounding code. Minimal, behavior-preserving edits.", &test),
        review_lens("rev_cohesion", "Review: cohesion", "Improve cohesion/structure: grouping of responsibilities, coupling, and function/module boundaries. Minimal, behavior-preserving.", &test),
        review_lens("rev_simplify", "Review: simplify", "Simplify: remove dead code, redundant abstractions, and needless complexity. Keep behavior and tests green.", &test),
        review_lens("rev_edges", "Review: edge cases", "Find edge/error cases the change may have missed; add handling and a test.", &test),
        agent("selfcheck", "Self-check", "coder", "Verify the diff matches the plan and remove any stray or debug changes."),
        agent("summarize", "Summarize", "coder", "Summarize what changed and propose a concise commit message."),
    ];

    PipelineDefinition {
        name: name.into(),
        working_dir,
        base_ref: None,
        env: Default::default(),
        default_model: None,
        roles,
        steps,
    }
}

#[tauri::command]
pub fn create_issue_pipeline(
    state: tauri::State<'_, Db>,
    name: String,
    working_dir: Option<String>,
    test_command: Option<String>,
) -> Result<Pipeline, String> {
    let def = issue_template(&name, working_dir.clone(), test_command);
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // Assign to the repo at working_dir if registered, else the sole repo. (2b)
    let repo = working_dir
        .as_deref()
        .and_then(|d| crate::repos::id_for_path(&conn, d))
        .or_else(|| crate::repos::sole_repo(&conn));
    pipeline::insert(&conn, def, repo.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_has_phases_and_valid_refs() {
        let def = issue_template("Implement an issue", Some("/repo".into()), Some("npm test".into()));
        assert!(def.validate().is_ok(), "template must validate");
        assert_eq!(def.roles.len(), 3);
        // plan(3) + approve-wait + implement + 4 reviews + selfcheck + summarize
        assert_eq!(def.steps.len(), 11);
        // The test command is baked into the implement gate.
        let json = serde_json::to_string(&def).unwrap();
        assert!(json.contains("npm test"));
        assert!(json.contains("{{task}}"));
    }
}
