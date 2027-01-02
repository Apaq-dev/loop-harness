//! Recipes as files. Pipelines can be exported to JSON files in a folder and
//! re-imported, so the loop config lives in editable files an agent can rewrite
//! (point a chat session at the folder, tell it what to change, then reload).

use std::path::PathBuf;

use rusqlite::Connection;
use tauri::{AppHandle, Manager};

use crate::db::Db;
use crate::model::PipelineDefinition;
use crate::pipeline::{self, PipelineSummary};
use crate::recipe_yaml;

fn dir_or_default(app: &AppHandle, dir: Option<String>) -> Result<PathBuf, String> {
    let p = match dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => PathBuf::from(d),
        None => app
            .path()
            .app_data_dir()
            .map_err(|e| e.to_string())?
            .join("recipes"),
    };
    std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
    Ok(p)
}

pub(crate) fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() { "recipe".into() } else { trimmed }
}

#[tauri::command]
pub fn default_recipes_dir(app: AppHandle) -> Result<String, String> {
    Ok(dir_or_default(&app, None)?.to_string_lossy().into_owned())
}

/// The active recipes folder: the configured `recipes_dir` setting, else default.
pub(crate) fn resolve_recipes_dir(app: &AppHandle) -> PathBuf {
    let configured = {
        let db = app.state::<Db>();
        db.0.lock().ok().and_then(|c| crate::settings::get(&c, "recipes_dir"))
    };
    configured
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dir_or_default(app, None).unwrap_or_default())
}

/// Write a pipeline to `<dir>/<slug>.json` (pretty, prompt-friendly). Returns the path.
#[tauri::command]
pub fn export_pipeline(
    app: AppHandle,
    state: tauri::State<'_, Db>,
    id: String,
    dir: Option<String>,
) -> Result<String, String> {
    let def = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        pipeline::fetch(&conn, &id)?.definition
    };
    let folder = dir_or_default(&app, dir)?;
    let file = folder.join(format!("{}.json", slug(&def.name)));
    let json = serde_json::to_string_pretty(&def).map_err(|e| e.to_string())?;
    std::fs::write(&file, json).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

/// Load every `*.json` recipe in the folder and upsert it (by name). Returns the
/// current pipeline list; per-file parse errors are reported in `errors`.
#[derive(serde::Serialize)]
pub struct ImportResult {
    pub pipelines: Vec<PipelineSummary>,
    pub imported: usize,
    pub errors: Vec<String>,
}

/// Per-repo recipe subfolder name under the recipes root: `recipes/<label>/`. (2b)
pub(crate) fn repo_subdir_name(label: &str) -> String {
    slug(label)
}

/// Load every recipe file in `folder` into the pipelines table (upsert by name),
/// tagging each with `repo_id`. Returns (imported_count, per-file errors).
pub(crate) fn import_dir(
    conn: &Connection,
    folder: &std::path::Path,
    repo_id: Option<&str>,
) -> (usize, Vec<String>) {
    let mut imported = 0;
    let mut errors = Vec::new();
    let entries = match std::fs::read_dir(folder) {
        Ok(e) => e,
        Err(_) => return (0, errors),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "yaml" | "yml" | "json") {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|s| match ext {
                "json" => serde_json::from_str::<PipelineDefinition>(&s).map_err(|e| e.to_string()),
                _ => recipe_yaml::parse(&s),
            });
        match parsed {
            Ok(def) => match pipeline::upsert_by_name(conn, def, repo_id) {
                Ok(_) => imported += 1,
                Err(e) => errors.push(format!("{name}: {e}")),
            },
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    (imported, errors)
}

/// Import each repo's `recipes/<label>/` subfolder (tagging pipelines with that
/// repo), plus any stray top-level files (untagged). (2b)
pub(crate) fn import_all(conn: &Connection, root: &std::path::Path) -> (usize, Vec<String>) {
    let mut imported = 0;
    let mut errors = Vec::new();
    for (id, label) in crate::repos::all_ids_labels(conn) {
        let (n, mut e) = import_dir(conn, &root.join(repo_subdir_name(&label)), Some(&id));
        imported += n;
        errors.append(&mut e);
    }
    // Legacy/loose top-level recipes (repo-less) still import so nothing silently
    // stops working before they're moved into a subfolder.
    let (n, mut e) = import_dir(conn, root, None);
    imported += n;
    errors.append(&mut e);
    (imported, errors)
}

/// One-time migration: when exactly one repo is registered, move any top-level
/// recipe files into that repo's `recipes/<label>/` subfolder so they're scoped.
/// Docs (`*.md`) stay at the root. Best-effort. (2b)
pub(crate) fn migrate_to_subfolders(conn: &Connection, root: &std::path::Path) {
    let Some(id) = crate::repos::sole_repo(conn) else { return };
    let Some(label) = crate::repos::label_for(conn, &id) else { return };
    let sub = root.join(repo_subdir_name(&label));
    let Ok(entries) = std::fs::read_dir(root) else { return };
    let mut moved = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !matches!(ext, "yaml" | "yml" | "json") {
            continue;
        }
        if !moved {
            let _ = std::fs::create_dir_all(&sub);
            moved = true;
        }
        if let Some(fname) = path.file_name() {
            let _ = std::fs::rename(&path, sub.join(fname));
        }
    }
}

#[tauri::command]
pub fn import_recipes(
    app: AppHandle,
    state: tauri::State<'_, Db>,
    dir: Option<String>,
) -> Result<ImportResult, String> {
    let conn = state.0.lock().map_err(|e| e.to_string())?;
    // An explicit `dir` imports just that folder (untagged); otherwise import
    // every repo's subfolder under the recipes root. (2b)
    let (imported, errors) = match dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => import_dir(&conn, &PathBuf::from(d), None),
        None => import_all(&conn, &resolve_recipes_dir(&app)),
    };
    Ok(ImportResult {
        pipelines: pipeline::list(&conn, None)?,
        imported,
        errors,
    })
}

/// Write the format doc + an example recipe into the folder, for a third-party
/// agent to read and edit. Overwrites the doc; writes the example only if absent.
#[tauri::command]
pub fn scaffold_recipes(
    app: AppHandle,
    state: tauri::State<'_, Db>,
    dir: Option<String>,
    repo_id: Option<String>,
) -> Result<String, String> {
    // Docs live at the recipes root; the example recipes go in the target repo's
    // subfolder (the named repo, else the sole one). (2b)
    let root = dir_or_default(&app, dir)?;
    std::fs::write(root.join("RECIPES.md"), RECIPE_DOC).map_err(|e| e.to_string())?;
    std::fs::write(root.join("EXPERTS.md"), EXPERTS_DOC).map_err(|e| e.to_string())?;
    let folder = {
        let conn = state.0.lock().map_err(|e| e.to_string())?;
        let rid = repo_id.or_else(|| crate::repos::sole_repo(&conn));
        match rid.and_then(|id| crate::repos::label_for(&conn, &id)) {
            Some(label) => root.join(repo_subdir_name(&label)),
            None => root.clone(),
        }
    };
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let example = folder.join("implement-an-issue.yaml");
    if !example.exists() {
        std::fs::write(&example, EXAMPLE_RECIPE).map_err(|e| e.to_string())?;
    }
    let babysit = folder.join("babysit-mr.yaml");
    if !babysit.exists() {
        std::fs::write(&babysit, BABYSIT_RECIPE).map_err(|e| e.to_string())?;
    }
    let advanced = folder.join("advanced-issue-java.yaml");
    if !advanced.exists() {
        std::fs::write(&advanced, ADVANCED_RECIPE).map_err(|e| e.to_string())?;
    }
    let demo = folder.join("artifacts-demo.yaml");
    if !demo.exists() {
        std::fs::write(&demo, DEMO_RECIPE).map_err(|e| e.to_string())?;
    }
    Ok(folder.to_string_lossy().into_owned())
}

const RECIPE_DOC: &str = AUTHORING_DOC;

/// The complete recipe-authoring reference. Scaffolded into the recipes folder
/// as `RECIPES.md` and kept in the repo as `docs/authoring-loops.md` — it must
/// be self-sufficient so an agent can author recipes from it alone, without the
/// source. Keep the two copies in sync when editing.
pub const AUTHORING_DOC: &str = r#"# Loop Harness — recipe authoring reference

This is the complete reference for writing **recipes** (loops). It is
self-contained: everything you need to author a working loop — the file format,
every placeholder, and how a loop actually executes — is here. You do not need
the app's source code.

Each `*.yaml` file in a repo's recipes subfolder (`recipes/<repo>/`) is one **recipe**: an ordered list of
**phases**, each phase a list of small, prompt-first **steps**. Edit a file, then
click **Reload** in the app (or save via the `loops_save` MCP tool, which
validates it). Starting a session also reloads recipes from their files first, so
a run always uses the latest — never a stale imported copy.

---

## 1. How a loop actually runs (read this first)

These are the execution facts that decide what your YAML can and cannot do.

### Where it runs — one git worktree per session
When you start a session, the harness creates a **fresh git worktree** of your
repo and runs the whole loop there, on a branch `loop/<id>`:
- The base repo is chosen as: the recipe's `working_dir`, else the **repo the loop
  belongs to** (its `recipes/<repo>/` subfolder), else the last-used repo from
  **Settings → Repositories**.
- **One worktree per session** — created once, before any phase runs. It is
  **not** per phase and **not** per loop iteration: every phase, every iteration,
  and every step of that session share the same worktree, so edits **accumulate**
  (that is the point — a loop refines the same working tree until its gate
  passes). Start N sessions and you get N independent worktrees.
- Worktrees live under the app data dir (`.../loop-harness/worktrees/<uuid>`).
  They are not auto-cleaned; the branch and checkout remain after the session.
- The only concurrency is across *sessions* — each session has its own worktree,
  so parallel sessions never collide. Within a single session, steps never run
  concurrently (see below).

### How steps run (what gets spawned)
- Steps in a phase run **one at a time, top to bottom**. There is no parallel or
  fan-out construct in the recipe format.
- An **agent step spawns the installed `claude` CLI headless** on your Claude
  subscription (no API key). A role's `model` / `permission` / `allow` become the
  CLI's model, permission-mode, and allowed-tools. A **gate step** runs its
  command as a subprocess in the worktree (see the next section).
- In a `loop:`, **every iteration re-runs all of the phase's steps in order** —
  a phase of `[coder, gate]` runs the coder then the gate on each pass, not just
  the gate.
- Across iterations, **each agent role keeps its own `claude` session and resumes
  it**, so on a retry the agent still remembers its earlier attempts. Your
  `feedback:` prompt therefore only needs to say what the gate reported and what
  to fix — not re-explain the whole task. (This conversational memory is *on top
  of* the files accumulating in the worktree.)

### What shell gate commands run in
A `gate:` command runs through the OS shell: `sh -c` on macOS/Linux, `cmd /C` on
Windows. **For portability, write gates in POSIX/bash.** On a Windows workstation
`cmd /C` cannot run `sh` syntax (pipelines of `grep`, `$(...)`, `&&` chains,
here-docs, etc.) — if your gate uses shell features, either put the logic in a
committed script and call it (`bash scripts/gate.sh`), or ensure Git Bash is used.
The agent's own tool calls already run under bash.

### Placeholders and where they are substituted
Substitution replaces `{{name}}` in text. It is applied to **agent-step prompts**
and to the **`gitlab_mr` gate's `project`/`mr` fields** — it is **NOT** applied to
shell `gate:` commands (a `{{task}}` inside a gate command stays literal).

| Placeholder      | Available where                     | Set by |
|------------------|-------------------------------------|--------|
| `{{task}}`       | agent prompts                       | the task text you type on ＋New / `sessions_start` / a batch item |
| `{{gate_output}}`| a loop's `feedback:` text           | the loop engine, each retry = the failing gate's captured output |
| `{{guidance}}`   | agent prompts after a `wait`        | the steering text a human types at the `wait` checkpoint |
| `{{mr_iid}}`     | agent prompts + `gitlab_mr` fields  | the MR babysitter when it launches a session |
| `{{mr_branch}}`  | agent prompts                       | the MR babysitter |

Only `{{task}}` is present on an ordinary run. `{{mr_iid}}`/`{{mr_branch}}` exist
only when launched by the MR babysitter.

### Passing state between steps = write files, not variables
**An agent step cannot set a placeholder for later steps.** The variable set is
fixed at launch. To hand data forward, an agent **writes a file in the worktree**
and later steps (agents *or* gate commands) read it. This is the intended pattern:
e.g. a planner writes `.loop/plan.md` and `.loop/scope.txt`; the scope-guard gate
reads `.loop/scope.txt`; a test-router writes `testng-issue.xml` and the test gate
runs it. State lives on disk, not in memory.

**Reserved `.loop/` files the engine understands:**
- `.loop/vars.env` — `KEY=VALUE` lines are merged into `{{placeholders}}` at
  substitution time (launch vars win). Lets a step hand a value — e.g. an MR iid —
  to a later agent prompt or the `gitlab_mr` gate's `mr:`.
- `.loop/context.txt` — appended to the knowledge-retrieval query of every agent
  step, so an early step can surface task-specific terms (issue title, modules,
  labels) that sharpen which memory is retrieved.
- `.loop/STOP` — if an agent writes it, the current loop ends immediately (not
  passed) with its content shown in the log. Use it when the loop can't succeed.
- `.loop/base.txt` — written by the engine: the session's base commit, so a
  scope-guard gate can `git diff` against it (catching new + committed files too). A step may overwrite it to move the diff base (e.g. after switching the worktree to the target branch) — it is re-read at every diff capture.
- `.loop/title.txt` — if a step writes it, its first line becomes the session's
  title (shown instead of the loop name in the Sessions list).
- `.loop/session.json` — written by the engine and refreshed after every step:
  the session's own facts. A step can read it (no DB client needed) for a
  retrospective, report, or cost check. Shape: `session_id`, `name`, `title`,
  `task`, `branch`, `status`, `cost_usd`, `tokens`, `steps[]` (each: `name`,
  `kind`, `round`, `status`, `exit_code`, `cost_usd`, `tokens`, `log` path),
  `checkpoints[]` (`step_name`, `approved`, `text`), and a `schema` version.
  Every gate/agent step also gets `LOOP_SESSION_ID`, `LOOP_STEP_NAME`,
  `LOOP_ROUND` and `LOOP_APP_DIR` in its environment. (The `sessions_facts`
  MCP tool returns the same JSON for driving a session from outside.)
- `.loop/artifacts/` — any file a step drops here is shown in the session's
  **Artifacts** tab, rendered by type: `.md`, `.html` (sandboxed — no scripts),
  `.svg`/`.png`/`.jpg`, `.json`, `.txt`, and **`.chart.json`** (a built-in
  bar/line chart — see below). Use it to emit a report, table, or chart; a
  self-contained SVG renders, but interactive JS does not (it's sandboxed).
  A chart spec looks like:
  `{"type":"bar","title":"Tests by module","data":[{"label":"web","value":42},{"label":"api","value":17}]}`
  (`type` is `bar` or `line`).

When starting a session from Claude Code, `sessions_start` also takes a `vars`
object to bind launch placeholders (e.g. `mr_iid`).

---

## 2. Top-level keys
- `name` (required): recipe name (also how it's matched on reload, within its repo).
- `working_dir`: an explicit base-repo override for the session's worktree. Optional;
  defaults to the repo the loop belongs to.
- `model`: default model for agent steps (e.g. `sonnet`, `opus`). Optional.
- `test`: default test command; run by any step written as `gate: tests`.
- `roles`: optional. If omitted, three defaults exist: `planner` (plan mode,
  no edits), `coder`, `reviewer`.
- `phases`: ordered list of phases (required to do anything).

```yaml
name: Implement an issue
working_dir: /path/to/repo      # optional; defaults to the loop's repo
model: sonnet                   # optional default for agent steps
test: npm test                  # what `gate: tests` runs
roles: [ ... ]
phases: [ ... ]
```

**More fields you can set:**
- Top-level: `base_ref` (git ref to branch the worktree from, e.g. `origin/main`,
  fetched first; defaults to the remote default branch `origin/HEAD`, or local HEAD with no remote) and `shell` (default shell for command gates — `bash`/`sh`/`cmd`/
  `powershell`; `bash` resolves to Git Bash on Windows).
- Roles: `effort` (`claude --effort`), `disallow` (deny tools even if otherwise
  allowed, e.g. `Bash(git push:*)`), and `mcp:` — the MCP servers the role may
  use. Omit = inherit your full Claude config (default); `[]` = none; a list
  (e.g. `[gitlab]`) starts only those in strict mode, cutting memory/startup/
  context. (`allow:` only gates permissions — servers start regardless; and
  claude.ai connectors can't be passed this way.) The step log shows what loaded. `mcp_required: [x]` aborts the step at startup if server x isn't connected. Call the `mcp_servers_list` MCP tool to see the exact names you can use.
- Agent steps: `cwd`, `add_dirs`. Command gates: `shell`, `cwd`, `env`.
- `gitlab_mr` gate: `manual_ok: true` passes a pipeline blocked only on manual jobs.

## 3. Roles (and experts)
A role is an agent persona. A recipe role whose `id` matches a saved **expert**
inherits that expert's system prompt and persistent **memory** automatically — so
keep ids stable (`monolith-coder`, `skeptic-reviewer`, …).

```yaml
roles:
  - id: coder
    name: Coder                 # optional label
    system: "One or two sentences of persona/guidance."   # optional
    model: sonnet               # optional per-role model (overrides top-level)
    permission: acceptEdits     # plan | acceptEdits | default | bypassPermissions
    allow: [Bash, Read, Edit, mcp__gitlab]   # tools allowed in headless runs
```

- `permission`: `plan` = cannot edit (planning only); `acceptEdits` = auto-accept
  file edits (default); `default` = normal prompting; `bypassPermissions` = full
  autonomy (use sparingly).
- **`allow:` is required for any non-trivial tool in these runs.** Runs are
  headless and cannot answer a permission prompt, so a tool that isn't allow-listed
  is effectively denied. Granularity is fine:
  - a whole MCP server: `mcp__gitlab` (allows every tool it exposes)
  - a single MCP tool: `mcp__gitlab__get_merge_request`
  - built-ins: `Bash`, `Read`, `Edit`, or command-scoped like `Bash(mvn:*)`
- **MCP servers come from your Claude settings, not from the recipe.** For a server
  to load in a headless run without an approval prompt, add it at **user scope**
  (`claude mcp add -s user ...`) — project-scoped `.mcp.json` servers need a trust
  prompt a headless run can't answer. Expert judgment vs. live facts: an expert's
  memory is for conventions/landmines (judgment); facts about the code (where it is,
  what calls it, test coverage) should come from a tool like Sourcegraph or grep at
  run time, and live facts win over memory.

**Experts / knowledge** are managed in the app or via MCP (`experts_save`,
`knowledge_add`), not in the recipe file. The recipe just references a role `id`.
See **EXPERTS.md** in this folder for the full expert + memory model and a worked
"create the experts via MCP" example.

## 4. Phases
A phase runs its steps in order. Plain phase = runs **once**. Add `loop:` to repeat
the phase until **all its gates pass** (an iteration fails at the first failing gate).

```yaml
phases:
  - name: Plan
    steps: [ ... ]              # runs once
  - name: Implement
    loop: { max: 8, feedback: "Tests failed:\n{{gate_output}}\nFix it." }
    steps: [ ... ]              # repeats until the last gate passes, up to max
```

A `loop:` accepts budget caps that also end it (guarding runaway cost/time). Any
cap tripping ends the loop:
```yaml
loop: { max: 10, cost: 8.0, tokens: 500000, timeout: 1800, feedback: "..." }
```
`max` = iterations, `cost` = USD, `tokens` = total tokens, `timeout` = seconds,
`feedback` = the prompt sent back to the agent on each retry (use `{{gate_output}}`).

## 5. Steps (prompt-first)
A phase's `steps:` is a list of these four shapes.

**Agent step** — a role + a concise prompt. Use a `|` block scalar so the prompt
can contain colons, punctuation, and multiple lines safely:
```yaml
- role: coder
  name: Write code              # optional label
  prompt: |
    Implement the plan for {{task}} with the smallest diff.
```

**Gate step** — a shell command that must exit 0; `tests` means the top-level
`test:` command. In a `loop:`, every gate must pass; the loop retries while any gate fails and
feeds the first failing gate's output back. (Remember: no placeholder substitution in gate commands.)
```yaml
- gate: tests                   # or any command, e.g. "cargo test"
- gate: bash scripts/scope-guard.sh && mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml
```

**MR gate** — an external gate that polls a GitLab merge request and passes when
its pipeline is green (and review threads resolved). Put it inside a `loop:` with
an agent step that fixes + pushes, to babysit the MR until mergeable. It blocks
while the pipeline is still running. (`project`/`mr` *are* substituted.)
```yaml
- gitlab_mr: "{{project}}"      # project path (group/repo) or a placeholder
  mr: "{{mr_iid}}"              # MR iid, or a literal like 42
  poll: 20                      # optional: seconds between polls (default 15)
  timeout: 2400                 # optional: max seconds to await the pipeline (default 1800)
  require_threads: true         # optional: also require resolved threads (default true)
```

**Wait step** — a human checkpoint. The session pauses (shows "waiting for you")
until the dev continues; any steering text they type is passed to later agent
steps as `{{guidance}}`:
```yaml
- wait: |
    Review the plan, then continue.
```
Inside a `loop:` phase the checkpoint also offers **Approve** vs **Request
changes**: approving lets the loop end (proceed); requesting changes makes the
`wait` "fail" with your feedback as `{{gate_output}}`, so the phase's agent
re-runs to revise and waits again — iterate until you approve. (An earlier step
that writes its output to `.loop/artifacts/` shows it right there in the
Artifacts tab for review.)

## 6. Gates, recapped
- `gate: <command>` — passes on exit 0. Runs in the session worktree via the OS
  shell (write bash). No placeholder substitution.
- `gate: tests` — shorthand for the top-level `test:` command.
- `gitlab_mr:` — external: polls an MR's head pipeline (+ threads) until terminal.

## 7. Tips / patterns
- Keep each step a single, focused instruction — small prompts keep agents on task.
- Put planning in a `plan`-permission role/phase so it can't edit code yet.
- Gate every loop. A loop with no gate just runs `max` times blindly.
- Pass data forward through files in the worktree (see §1), never expecting an
  agent to "return a value".
- Review phases: one concern per phase (correctness, then scope/simplicity, …),
  each re-running the gate after edits. Put the skeptical reviewer on a *different*
  model than the coder.
- Tiered tests for slow suites: run a fast, per-issue targeted subset inside the
  loop; defer the full/slow suite to CI via a `gitlab_mr` gate (see the
  `babysit-mr` recipe).
- Add `max` + `cost` caps to every loop so a stuck agent can't run away.

## 8. Worked example — advanced Java / Maven loop
This is the shipped `advanced-issue-java.yaml` in full: a hardened loop for a
large legacy monolith. Deterministic gates interlock with agent steps, a
skeptical reviewer runs on a *different* model than the coder, scope is pinned to
an approved file list, and tests are tiered (a fast per-issue suite in the loop;
the full slow suite deferred to CI).

```yaml
name: Advanced issue loop (Java / Maven)
# Set working_dir to your repo and run with the issue text as the task.
# working_dir: /path/to/your/monolith
test: mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml
shell: bash               # gates are bash (resolved to Git Bash on Windows)

# Role ids match experts you create later (monolith-coder, skeptic-reviewer,
# test-router) so each inherits that expert's prompt + memory once it exists.
roles:
  - id: planner
    name: Planner
    permission: acceptEdits   # writes .loop/ files; a gate enforces "no code edits"
    allow: [Bash, Read, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      You plan a change to a large legacy Java/Maven monolith. Write ONLY files under
      .loop/ — never edit code. Use Sourcegraph/grep to locate the exact code and the
      tests that cover it. Prefer the smallest possible change; no unrelated refactors.
  - id: monolith-coder
    name: Monolith Coder
    model: sonnet
    permission: acceptEdits
    allow: [Bash, Read, Edit, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      Implement the approved plan with the SMALLEST correct change that follows existing
      patterns. Only edit files listed in .loop/scope.txt. Never refactor unrelated code.
      Your memory holds conventions + landmines (judgment); for FACTS (where code lives, what
      references it, what tests cover it) query Sourcegraph/grep — live facts win over memory.
  - id: test-router
    name: Test Router
    model: sonnet
    permission: acceptEdits
    allow: [Bash, Read, Edit, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      You maintain testng-issue.xml at the repo root: a focused TestNG suite listing ONLY the
      tests that cover this change (find them via Sourcegraph/grep). Keep it fast — it is the
      per-issue smoke set the implement loop gates on.
  - id: skeptic-reviewer
    name: Skeptic Reviewer
    model: opus
    permission: acceptEdits
    allow: [Bash, Read, Edit, Grep, Glob, mcp__sourcegraph]
    system: |
      You are a hostile reviewer. Assume the change is BROKEN until the tests and your own
      reading prove otherwise. Review ONLY the diff, for the single concern you are given.
      Make minimal, behavior-preserving edits. Never expand scope. Use Sourcegraph to check
      blast radius (other callers/tests) before you pass it.

phases:
  - name: Plan & approve
    # Interactive loop: the planner writes the plan, you review it in the Artifacts
    # tab, and Approve to continue or Request changes (the planner revises + waits
    # again). Iterates until you approve.
    loop:
      max: 20
      feedback: |
        Revise the plan per this feedback, then stop and wait for review again:
        {{gate_output}}
    steps:
      - role: planner
        prompt: |
          Issue: {{task}}
          1) Restate it as 3-5 acceptance criteria.
          2) Using Sourcegraph/grep, identify the exact files to change and the tests covering them.
          3) Write the file list (one path per line) to .loop/scope.txt, the plan to
             .loop/artifacts/plan.md (it shows in the session's Artifacts tab), and the
             issue's key terms (title, modules, labels) to .loop/context.txt.
          Write ONLY under .loop/; do not touch code.
      - name: no code edits during planning
        gate: |
          changed=$(git status --porcelain | grep -v '\.loop/' || true)
          if [ -n "$changed" ]; then echo "Planner changed files outside .loop/:"; echo "$changed"; exit 1; fi
      - wait: |
          Review the plan in the Artifacts tab. Approve to continue, or Request changes
          with feedback and the planner will revise it.

  - name: Build the per-issue test suite
    steps:
      - role: test-router
        prompt: |
          Create/maintain testng-issue.xml (repo root) with ONLY the tests that cover this change,
          per the plan. This focused suite is the fast gate for the next phase.

  - name: Implement
    loop:
      max: 10
      cost: 8.0
      feedback: |
        The gate failed:
        {{gate_output}}
        Fix it. Stay strictly within .loop/scope.txt; do not touch other files.
    steps:
      - role: monolith-coder
        prompt: |
          Implement the approved plan for: {{task}}. Smallest change, existing patterns.
          Only edit files in .loop/scope.txt.
      - name: scope + build + targeted tests
        gate: |
          base=$(cat .loop/base.txt 2>/dev/null || git rev-parse HEAD)
          { git diff --name-only "$base"; git ls-files --others --exclude-standard; } \
            | grep -v '^\.loop/' | sort -u > .loop/_changed.txt
          if [ -s .loop/scope.txt ]; then
            extra=$(grep -vxF -f .loop/scope.txt .loop/_changed.txt || true)
            if [ -n "$extra" ]; then echo "OUT OF SCOPE files changed:"; echo "$extra"; exit 1; fi
          fi
          mvn -q -DskipTests compile && mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Review - correctness & edge cases
    loop: { max: 2 }
    steps:
      - role: skeptic-reviewer
        prompt: |
          Concern: correctness & edge cases. Review ONLY the diff. Assume broken until proven.
      - gate: mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Review - simplify & scope
    loop: { max: 2 }
    steps:
      - role: skeptic-reviewer
        prompt: |
          Concern: remove out-of-scope changes, dead code, needless complexity. Diff only.
      - name: scope + targeted tests
        gate: |
          base=$(cat .loop/base.txt 2>/dev/null || git rev-parse HEAD)
          { git diff --name-only "$base"; git ls-files --others --exclude-standard; } \
            | grep -v '^\.loop/' | sort -u > .loop/_changed.txt
          if [ -s .loop/scope.txt ]; then
            extra=$(grep -vxF -f .loop/scope.txt .loop/_changed.txt || true)
            if [ -n "$extra" ]; then echo "OUT OF SCOPE files changed:"; echo "$extra"; exit 1; fi
          fi
          mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Document & wrap
    steps:
      - role: monolith-coder
        prompt: |
          Update docs/comments for the change. Verify the diff matches .loop/artifacts/plan.md and stays in
          scope. Propose a concise commit message. Do not change behavior.
          Finally, write a short run summary to .loop/artifacts/summary.md (what changed, files
          touched, which acceptance criteria are met, and the proposed commit message) — it shows
          up in the session's Artifacts tab.

  - name: Final review & push
    steps:
      - wait: |
          Review the full diff. When ready: commit, push the branch, and open a DRAFT MR.
          The full very slow CI suite runs once the MR leaves draft — to babysit it to green, run the
          separate 'babysit-mr' recipe with the project/MR bound (then mark the MR ready).
```

How it maps to the rules above:
- **Plan & approve** is an interactive loop: the planner writes `.loop/scope.txt`, `.loop/context.txt`, and the plan to `.loop/artifacts/plan.md` (shown in the Artifacts tab); a gate keeps it plan-only; the `wait` lets you **Approve** or **Request changes** — on changes the planner revises and waits again (iterate until you approve).
- **Build the per-issue test suite** writes `testng-issue.xml` (again, a file) — the fast gate for the loop.
- **Implement** is the one heavy loop: the coder edits, then a single bash gate does three things in order — scope-guard (diff ⊆ `.loop/scope.txt`), compile, targeted tests — and `{{gate_output}}` feeds failures back. `max: 10` + `cost: 8.0` cap it.
- **Review** phases run the skeptic on **opus** while the coder is **sonnet**, one concern per phase, re-gating after edits.
- **Final review & push** is a human checkpoint; the full very slow CI suite is handed to the separate `babysit-mr` recipe (its `gitlab_mr` gate) rather than run in the loop.

## 9. Runtime internals (appendix)
Not needed to author a loop, but it explains *why* loops behave as they do —
especially the **two different "sessions"** the system tracks.

### Two kinds of session — don't conflate them
- **Harness session** — one execution of a recipe. Has its own UUID, owns the git
  worktree, carries a status (`running` / `waiting` / `interrupted` / `passed` /
  `failed`), accumulates cost/tokens, and is persisted in SQLite so it survives an
  app restart. This is what the Sessions dashboard shows.
- **claude session** — a `claude` CLI conversation thread. The harness mints a
  UUID for it and passes `--session-id <uuid>`, so it owns the id up front. One
  claude session exists **per agent step** (per step id) — *not* one per harness
  session.

### claude session lifecycle
1. **Create.** The first time an agent step runs, the harness launches
   `claude -p --session-id <uuid> ...` with the prompt on **stdin** (kept off argv
   so it can't clash with variadic flags). The role's settings become flags:
   `--permission-mode`, `--model` (the role `model`, else the recipe default),
   `--allowedTools` (your `allow:` list, comma-joined), `--append-system-prompt`
   (the role/expert system prompt), and `--add-dir` for any extra paths.
2. **Resume across iterations.** On every later iteration of the *same* loop phase,
   that step re-runs with `--resume <uuid>` and the `feedback:` prompt. The agent
   keeps its **entire prior conversation** — what it changed, what the gate
   reported — which is why feedback prompts can be terse.
3. **Thread scope = step, not role.** Each step id has its own thread. Different
   roles have separate threads (obviously), but the **same role used in two phases
   also gets two independent threads** — e.g. the skeptic reviewer in
   "Review – correctness" does not remember "Review – simplify". A thread lives and
   dies within its one loop phase.
4. **Billing.** Every launch removes `ANTHROPIC_API_KEY` from the child's
   environment, so runs always bill your Claude **subscription / OAuth login**,
   never API pricing — even if a key is set in your shell.
5. **Streaming.** The CLI runs with
   `--output-format stream-json --include-partial-messages --verbose`; the harness
   parses that event stream into the live log and reads the final result event for
   the step's cost/tokens.

### Crash safety & resume
After each **completed iteration**, the harness checkpoints the loop state to the
session's `resume_state_json`: the iteration count, each child's claude session id,
accumulated cost/tokens, and the last gate output. If the app is killed mid-run,
the session is marked `interrupted` on next launch and (with auto-resume on)
re-driven from its current step; the loop restores the checkpoint and continues at
the **next** iteration, each agent `--resume`-ing its exact thread with budgets
intact. Limits: a crash *mid-iteration* re-runs that whole iteration, and a loop's
`timeout` clock restarts on resume.

### Wait checkpoints
A `wait` step puts the **harness** session into `waiting` with **no claude process
running** at all; it blocks until you continue in the app. Whatever you type there
is delivered to subsequent agent steps as `{{guidance}}`.
"#;

/// Complete experts + knowledge reference. Scaffolded into the recipes folder as
/// `EXPERTS.md` and kept in the repo as `docs/experts.md` — self-sufficient so an
/// agent can create/seed experts from it alone, especially via MCP. Keep in sync.
pub const EXPERTS_DOC: &str = r#"# Loop Harness — experts & knowledge reference

An **expert** is a reusable agent persona: a saved system prompt plus accumulating
**memory**. When a recipe role's `id` matches an expert's **role id** (in the same
repo), that expert's prompt and its most relevant memory are injected into the
agent for that step. Experts keep durable judgment (conventions, landmines, review
standards) out of recipes and reusable across them. Experts are **scoped per repo**
— two repos can each define their own `coder`. This reference is self-contained —
everything needed to create and seed experts, especially **via the MCP tools**, is here.

## The one binding: role_id == recipe role id
The *only* link between an expert and a recipe is the **role id**. Set the expert's
`role_id` to the recipe role id it should back (e.g. `monolith-coder`), in the right
repo. The app assigns an opaque surrogate `id` (memory is keyed by it); you don't
set it. Nothing else connects an expert to a recipe.

## The expert record (fields)
- `role_id` — the binding key; set it to the recipe role id. Unique per repo.
- `id` — opaque surrogate assigned by the app (memory is stored under it). Leave empty when creating.
- `repo_id` — the repo the expert belongs to.
- `name` (required) — display name; also shown to the agent as `# Expert: <name>`.
- `domain` (optional) — free-form category label (e.g. `java-monolith`); organizational only.
- `system_prompt` (optional) — the persona/instructions injected for matching steps.
- `model` (optional) — used when a matching recipe role doesn't set its own.
- `permission_mode` (default `acceptEdits`) — `default|acceptEdits|plan|bypassPermissions`; used when the role omits `permission`.
- `mcp` (optional) — default MCP server names a matching role inherits when it
  omits `mcp:` (see the authoring reference for what `mcp:` does).
- `created_at` — set automatically.

**How model & permission apply.** At run time a recipe role inherits the expert's
`model` and `permission` for whichever it does not set itself; a value on the role
always wins. So set the common default on the expert and override per-recipe on the
role. (The role still governs everything else — allow-list, system prompt, etc.)

## Memory (knowledge)
Experts accumulate small tagged notes, retrieved and injected at run time. An
expert's memory is stored under the key `expert:<id>`. Each entry has:
- `kind` — by convention `convention | fix | pitfall | pref` (free text accepted).
- `title` — short label.
- `body` — the note itself.
- `tags` — comma-separated keywords.
- `weight` — relevance multiplier (default `1.0`; raise to make an entry stickier).

**How retrieval works — weighted keyword overlap, not semantic search.** Each entry
scores by where the step prompt's words hit it: **+3** in the `title`, **+2** in
`tags`, **+1** in `body` (case-insensitive), summed, then **divided by √(entry
length)** so a short precise note isn't buried by a long one, then × `weight`. Only
words of **3+ characters** count, and a small stop-word list is ignored. Top ~6
entries (score > 0) are injected each step as `- [kind] title: body`. Consequences:
- **Put the trigger word in the `title`** (3× a body hit); `tags` are 2×.
- **Two-letter words never match** (e.g. "db", "id") — spell them out.
- **`weight`** multiplies the normalized score; raise it to pin must-apply rules.

## What the agent actually receives
For a step whose role matches an expert, the `--append-system-prompt` is assembled
additively (nothing replaces the role's own prompt), in this order:
1. the recipe role's `system` (if any), then
2. up to ~5 relevant **project** knowledge entries (see below), then
3. `# Expert: <name>` + the expert's `system_prompt` + its top-6 relevant memory.

## Project knowledge vs expert memory
The same store also holds **project** knowledge, keyed by a *project* rather than an
expert. At run time the project key is the session's **repo path** (not the literal
`default`), so a memory added under `project: "default"` will **not** be retrieved in
a real repo session. Prefer **expert** memory: `knowledge_add` with `expert` + `repo`
keys it to the expert's stable id, which reliably matches the role at run time.

## Doing it all from Claude Code (MCP)
With the loop-harness MCP server connected, these tools manage experts + memory —
no app UI needed. Experts are **per repo**; pass `repo` (a registered repo's label
or path) — it defaults to the sole repo when you only have one.

- `experts_list` — args: `repo` (optional). Shows each expert's **role id** + its
  surrogate **id** (needed for `experts_delete`).
- `experts_save` — create/update an expert in a repo. Args: `name` (required), `id`
  (**the recipe role id it backs**), `repo`, `system_prompt`, `model`, `permission`
  (`default|acceptEdits|plan|bypassPermissions`), `domain`, `mcp`. Upserts on (repo, role id).
- `experts_delete` — args: `id` (the role id, + `repo`) or the surrogate id from
  `experts_list`. (Memory rows are left behind, reusable if it returns.)
- `knowledge_add` — add one memory entry. Args: `title` (required), `body`
  (required), then `expert` (a **role id**) + `repo` to attach to that expert
  (create it first) **or** `project`; `kind` (`convention|fix|pitfall|pref`),
  `tags` (comma-separated), `weight` (number, default 1.0 — raise to pin a rule).
- `knowledge_list` — list entries for an `expert` (role id, + `repo`) or a `project`.

### Worked example — create the advanced recipe's experts via MCP
These ids match the roles in `advanced-issue-java.yaml`.

```json
experts_save {
  "id": "monolith-coder",
  "name": "Monolith Coder",
  "domain": "java-monolith",
  "system_prompt": "Implement the approved plan with the smallest correct change that follows existing patterns. Only edit files listed in .loop/scope.txt. Never refactor unrelated code. Apply remembered conventions/landmines; get facts (where code lives, what references it) from Sourcegraph/grep, which win over memory."
}

experts_save {
  "id": "skeptic-reviewer",
  "name": "Skeptic Reviewer",
  "domain": "review",
  "system_prompt": "Hostile reviewer. Assume the change is broken until tests and your own reading prove otherwise. Review only the diff for the single concern given. Minimal, behavior-preserving edits; never expand scope. Check blast radius via Sourcegraph before passing."
}

experts_save {
  "id": "test-router",
  "name": "Test Router",
  "domain": "testng",
  "system_prompt": "Maintain testng-issue.xml at the repo root with ONLY the tests covering the current change (find them via Sourcegraph/grep). Keep it fast — it is the per-issue smoke gate."
}
```

Seed memory — durable judgment/landmines, not facts — attaching it with `expert`:

```json
knowledge_add { "expert": "monolith-coder", "kind": "convention",
  "title": "DAO layering",
  "body": "Service methods must not touch JDBC directly; go through the *Dao classes.",
  "tags": "dao, jdbc, service, persistence" }

knowledge_add { "expert": "monolith-coder", "kind": "pitfall",
  "title": "Static singletons in legacy util",
  "body": "LegacyContext.get() caches per-thread; never call it from a static initializer — it NPEs under the test runner.",
  "tags": "legacycontext, singleton, static, npe, tests" }

knowledge_add { "expert": "skeptic-reviewer", "kind": "pref",
  "title": "Check transaction boundaries",
  "body": "For changes touching @Transactional methods, verify no new call escapes the tx; flag silent rollbacks.",
  "tags": "transactional, transaction, rollback, spring" }
```

Verify:
```json
experts_list {}
knowledge_list { "expert": "monolith-coder" }
```

## Tips
- Keep `id` == the recipe role id. It is the only link.
- Memory = durable judgment (conventions, landmines, review standards, prefs).
  Facts about the current code should come from Sourcegraph/grep at run time —
  live facts beat memory.
- Make memory retrievable: real keywords in `title`/`body`/`tags`; raise `weight`
  on the non-negotiables (keyword-overlap retrieval, no embeddings).
- Never put secrets/tokens in memory — it is plain text in the DB and is injected
  into prompts.
- Model and permission: set the common default on the expert; a recipe role
  overrides either by setting it explicitly.
"#;

const EXAMPLE_RECIPE: &str = r#"name: Implement an issue
# working_dir: /path/to/your/repo
test: echo "set your test command" && false

phases:
  - name: Plan
    steps:
      - role: planner
        prompt: |
          Restate this issue as 3-5 acceptance criteria: {{task}}
      - role: planner
        prompt: |
          List the files and functions involved and the patterns to follow. No code.
      - role: planner
        prompt: |
          Write a concise, ordered implementation plan and note risks. No code.

  - name: Approve plan
    steps:
      - wait: |
          Review the plan above. Edit files or type guidance, then continue.

  - name: Implement
    loop:
      max: 8
      feedback: |
        The tests did not pass:
        {{gate_output}}
        Fix the implementation.
    steps:
      - role: coder
        prompt: |
          Implement the plan for this issue ({{task}}).
          Smallest diff that follows existing patterns.
      - gate: tests

  - name: Review - code style
    loop: { max: 2 }
    steps:
      - role: reviewer
        prompt: |
          Review ONLY for code style: naming, formatting, and idioms consistent
          with the surrounding code. Minimal, behavior-preserving edits.
      - gate: tests

  - name: Review - simplify
    loop: { max: 2 }
    steps:
      - role: reviewer
        prompt: |
          Simplify: remove dead code, redundant abstractions, needless complexity.
          Keep behavior and tests green.
      - gate: tests

  - name: Wrap
    steps:
      - role: coder
        prompt: |
          Verify the diff matches the plan, remove stray changes, and propose a
          concise commit message.
"#;

const BABYSIT_RECIPE: &str = r#"name: Babysit a GitLab MR
# Run this against an MR (bind {{project}} and {{mr_iid}}, e.g. from the Fleet
# GitLab panel or a batch). It loops: the agent uses your GitLab MCP (configured
# in your Claude settings) to read CI + review threads and reply/resolve, pushes
# fixes via git, then the mr gate waits for CI. It stops when the pipeline is
# green and threads are resolved.
# working_dir: /path/to/your/repo

# The role must `allow:` the tools it uses — these headless runs can't answer a
# permission prompt. `mcp__gitlab` = the gitlab MCP from your Claude settings
# (rename to match your server). No MCP config or tokens live in the recipe.
roles:
  - id: sitter
    name: MR Sitter
    system: |
      You babysit a GitLab merge request. Use the gitlab MCP tools to read the
      pipeline status, jobs, and review threads, and to reply to/resolve threads.
      Use git (Bash) to check out the branch, make the smallest correct fix, and
      push. Be concise.
    permission: acceptEdits
    allow: [Bash, Read, Edit, Write, Grep, Glob, mcp__gitlab]

phases:
  - name: Babysit
    loop:
      max: 20
      feedback: |
        The merge request is not mergeable yet:
        {{gate_output}}
        Use the gitlab MCP to inspect the failing jobs and unresolved threads,
        fix on branch {{mr_branch}}, push, and reply to the threads you addressed.
    steps:
      - role: sitter
        prompt: |
          Merge request !{{mr_iid}} in project {{project}} (branch {{mr_branch}})
          needs work. Using the gitlab MCP tools, inspect the head pipeline and
          unresolved review threads. Check out the branch, make the smallest fix
          for the CI failures and review comments, commit, push, and reply to the
          threads you resolved.
      - gitlab_mr: "{{project}}"
        mr: "{{mr_iid}}"
        poll: 20
        timeout: 2400
"#;

const ADVANCED_RECIPE: &str = r#"name: Advanced issue loop (Java / Maven)
# An advanced dev loop for a large legacy Java/Maven + TestNG monolith.
# Principles (see the "Loop Engineering" notes): deterministic gates interlock with
# agent steps; a separate skeptical reviewer on a different model; tight scope control;
# tiered tests (fast targeted suite in the loop, full slow suite deferred to CI).
# Set working_dir to your repo and run with the issue as the task.
# working_dir: /path/to/your/monolith
# base_ref: origin/main   # branch the session worktree from here (fetched first)
test: mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml
shell: bash               # gates are bash (resolved to Git Bash on Windows)

# Roles use ids that match experts you create later (monolith-coder, skeptic-reviewer,
# test-router) so each inherits that expert's prompt + memory once it exists.
# `mcp__sourcegraph` is allowed so the agents can search the monolith if you have the
# Sourcegraph MCP configured in your Claude settings (harmless if not).
roles:
  - id: planner
    name: Planner
    # Needs to WRITE the .loop/ plan files, so acceptEdits (not plan mode, which
    # refuses edits); a gate after the phase enforces "no code edits".
    permission: acceptEdits
    allow: [Bash, Read, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      You plan a change to a large legacy Java/Maven monolith. Write ONLY files under
      .loop/ — never edit code. Use Sourcegraph/grep to locate the exact code and the
      tests that cover it. Prefer the smallest possible change; no unrelated refactors.
  - id: monolith-coder
    name: Monolith Coder
    model: sonnet
    permission: acceptEdits
    allow: [Bash, Read, Edit, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      Implement the approved plan with the SMALLEST correct change that follows existing
      patterns. Only edit files listed in .loop/scope.txt. Never refactor or "improve"
      unrelated code; if tempted, note it and leave it.
      Your memory holds conventions + landmines (judgment) — apply it. For FACTS (where code
      lives, what references it, what tests cover it) query Sourcegraph/grep, not memory; live
      facts win over anything remembered.
  - id: test-router
    name: Test Router
    model: sonnet
    permission: acceptEdits
    allow: [Bash, Read, Edit, Write, Grep, Glob, mcp__sourcegraph]
    system: |
      You maintain testng-issue.xml at the repo root: a focused TestNG suite listing ONLY the
      tests that cover this change (find them via Sourcegraph/grep). Keep it fast — it is the
      per-issue smoke set the implement loop gates on.
  - id: skeptic-reviewer
    name: Skeptic Reviewer
    model: opus
    permission: acceptEdits
    allow: [Bash, Read, Edit, Grep, Glob, mcp__sourcegraph]
    system: |
      You are a hostile reviewer. Assume the change is BROKEN until the tests and your own
      reading prove otherwise. Review ONLY the diff, for the single concern you are given.
      Make minimal, behavior-preserving edits. Never expand scope.
      Use Sourcegraph to check blast radius — other callers/tests that reference what changed —
      before you pass it. Your memory is review standards/judgment; facts come from Sourcegraph.

phases:
  - name: Plan & approve
    # Interactive loop: the planner writes the plan, you review it in the Artifacts
    # tab, and Approve to continue or Request changes (the planner revises + waits
    # again). Iterates until you approve.
    loop:
      max: 20
      feedback: |
        Revise the plan per this feedback, then stop and wait for review again:
        {{gate_output}}
    steps:
      - role: planner
        prompt: |
          Issue: {{task}}
          1) Restate it as 3-5 acceptance criteria.
          2) Using Sourcegraph/grep, identify the exact files to change and the tests covering them.
          3) Write the file list (one path per line) to .loop/scope.txt, the plan to
             .loop/artifacts/plan.md (it shows in the session's Artifacts tab), and the
             issue's key terms (title, modules, labels) to .loop/context.txt.
          Write ONLY under .loop/; do not touch code.
      - name: no code edits during planning
        gate: |
          changed=$(git status --porcelain | grep -v '\.loop/' || true)
          if [ -n "$changed" ]; then echo "Planner changed files outside .loop/:"; echo "$changed"; exit 1; fi
      - wait: |
          Review the plan in the Artifacts tab. Approve to continue, or Request changes
          with feedback and the planner will revise it.

  - name: Build the per-issue test suite
    steps:
      - role: test-router
        prompt: |
          Create/maintain testng-issue.xml (repo root) with ONLY the tests that cover this change,
          per the plan. This focused suite is the fast gate for the next phase.

  - name: Implement
    loop:
      max: 10
      cost: 8.0
      feedback: |
        The gate failed:
        {{gate_output}}
        Fix it. Stay strictly within .loop/scope.txt; do not touch other files.
    steps:
      - role: monolith-coder
        prompt: |
          Implement the approved plan for: {{task}}. Smallest change, existing patterns.
          Only edit files in .loop/scope.txt.
      - name: scope + build + targeted tests
        gate: |
          base=$(cat .loop/base.txt 2>/dev/null || git rev-parse HEAD)
          { git diff --name-only "$base"; git ls-files --others --exclude-standard; } \
            | grep -v '^\.loop/' | sort -u > .loop/_changed.txt
          if [ -s .loop/scope.txt ]; then
            extra=$(grep -vxF -f .loop/scope.txt .loop/_changed.txt || true)
            if [ -n "$extra" ]; then echo "OUT OF SCOPE files changed:"; echo "$extra"; exit 1; fi
          fi
          mvn -q -DskipTests compile && mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Review - correctness & edge cases
    loop: { max: 2 }
    steps:
      - role: skeptic-reviewer
        prompt: |
          Concern: correctness & edge cases. Review ONLY the diff. Assume broken until proven.
      - gate: mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Review - simplify & scope
    loop: { max: 2 }
    steps:
      - role: skeptic-reviewer
        prompt: |
          Concern: remove out-of-scope changes, dead code, needless complexity. Diff only.
      - name: scope + targeted tests
        gate: |
          base=$(cat .loop/base.txt 2>/dev/null || git rev-parse HEAD)
          { git diff --name-only "$base"; git ls-files --others --exclude-standard; } \
            | grep -v '^\.loop/' | sort -u > .loop/_changed.txt
          if [ -s .loop/scope.txt ]; then
            extra=$(grep -vxF -f .loop/scope.txt .loop/_changed.txt || true)
            if [ -n "$extra" ]; then echo "OUT OF SCOPE files changed:"; echo "$extra"; exit 1; fi
          fi
          mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml

  - name: Document & wrap
    steps:
      - role: monolith-coder
        prompt: |
          Update docs/comments for the change. Verify the diff matches .loop/artifacts/plan.md and stays in
          scope. Propose a concise commit message. Do not change behavior.
          Finally, write a short run summary to .loop/artifacts/summary.md (what changed, files
          touched, which acceptance criteria are met, and the proposed commit message) — it shows
          up in the session's Artifacts tab.

  - name: Final review & push
    steps:
      - wait: |
          Review the full diff. When ready: commit, push the branch, and open a DRAFT MR.
          The full very slow CI suite runs once the MR leaves draft — to babysit it to green, run the
          separate 'babysit-mr' recipe with {{project}}/{{mr_iid}} bound (then mark the MR ready).
"#;

/// A no-agent demo: each gate writes one artifact of every supported type into
/// `.loop/artifacts/`, so running it populates the session's Artifacts tab (and
/// its 8 phases exercise the loop graph) without spending anything. (#29 demo)
const DEMO_RECIPE: &str = r#"name: Artifacts demo
# Run this to see every artifact renderer + the loop graph, with no agent spend:
# each phase's gate just writes a file into .loop/artifacts/.
shell: bash
phases:
  - name: Markdown
    steps:
      - name: write report.md
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/report.md <<'MD'
          # Run report
          A **Markdown** artifact, rendered on a clean sheet.
          - acceptance criterion one
          - acceptance criterion two
          Some `inline code`, a [link](https://example.com), and a block:
          ```
          mvn -q test -Dsurefire.suiteXmlFiles=testng-issue.xml
          ```
          MD
  - name: HTML
    steps:
      - name: write dashboard.html
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/dashboard.html <<'HTML'
          <h2>HTML dashboard</h2>
          <p>Rendered in a sandboxed iframe (no scripts, no app access).</p>
          <table>
            <tr><th>Module</th><th>Tests</th></tr>
            <tr><td>web</td><td>42</td></tr>
            <tr><td>api</td><td>17</td></tr>
          </table>
          HTML
  - name: SVG
    steps:
      - name: write diagram.svg
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/diagram.svg <<'SVG'
          <svg xmlns='http://www.w3.org/2000/svg' width='240' height='90'>
            <rect x='5' y='5' width='230' height='80' rx='12' fill='#ececfb' stroke='#8b8bf0' stroke-width='2'/>
            <text x='120' y='52' text-anchor='middle' font-family='sans-serif' font-size='18' fill='#4a46c4'>SVG artifact</text>
          </svg>
          SVG
  - name: JSON
    steps:
      - name: write data.json
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/data.json <<'JSON'
          { "ok": true, "files_changed": 3, "modules": ["web", "api"], "nested": { "a": 1, "b": [1, 2, 3] } }
          JSON
  - name: Bar chart
    steps:
      - name: write tests.chart.json
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/tests.chart.json <<'CHART'
          { "type": "bar", "title": "Tests by module",
            "data": [ {"label":"web","value":42}, {"label":"api","value":17}, {"label":"core","value":63}, {"label":"ui","value":28} ] }
          CHART
  - name: Line chart
    steps:
      - name: write trend.chart.json
        gate: |
          mkdir -p .loop/artifacts
          cat > .loop/artifacts/trend.chart.json <<'CHART'
          { "type": "line", "title": "Iterations to green",
            "data": [ {"label":"run 1","value":5}, {"label":"run 2","value":3}, {"label":"run 3","value":4}, {"label":"run 4","value":1} ] }
          CHART
  - name: Image
    steps:
      - name: write sample.png
        gate: |
          mkdir -p .loop/artifacts
          printf '%s' 'iVBORw0KGgoAAAANSUhEUgAAAKAAAABGCAYAAABL0p+yAAAA1UlEQVR4nO3bIQEAMRDEwPNZSfX3OuqglRHwA4YvCN1Z67tQmXoA/yZAUgIkJUBSAiQlQFICJCVAUgIkJUBSAiQlQFICJCVAUgIkJUBSAiQlQFICJCVAUgIkJUBSAiQlQFICJDV7nwsVAZISICkBkhIgKQGSEiApAZISICkBkhIgKQGSEiApAZISICkBkhIgKQGSEiApnxBSAiQlQFICJCVAUgIkJUBSAiQlQFICJCVAUgIkJUBSAiQlQFICJCVAUgIkJUBSAiQlQFICJCVAUgIkJUBSD0Tt8M1H2BWnAAAAAElFTkSuQmCC' \
            | openssl base64 -A -d > .loop/artifacts/sample.png
  - name: Text
    steps:
      - name: write notes.txt
        gate: |
          mkdir -p .loop/artifacts
          printf 'A plain text artifact.\nShown verbatim in a monospace box.\n' > .loop/artifacts/notes.txt
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_recipe_parses() {
        // The scaffolded examples must be valid.
        recipe_yaml::parse(EXAMPLE_RECIPE).expect("example recipe must parse");
        recipe_yaml::parse(BABYSIT_RECIPE).expect("babysit recipe must parse");
        recipe_yaml::parse(ADVANCED_RECIPE).expect("advanced recipe must parse");
        recipe_yaml::parse(DEMO_RECIPE).expect("demo recipe must parse");
    }

    #[test]
    fn slugify() {
        assert_eq!(slug("Implement an issue"), "implement-an-issue");
        assert_eq!(slug("  !!  "), "recipe");
        assert_eq!(slug("fix/bug #3"), "fix-bug--3");
    }
}
