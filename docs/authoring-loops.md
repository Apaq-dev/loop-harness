# Loop Harness — recipe authoring reference

> This is the canonical copy. The same text is scaffolded into your recipes
> folder as `RECIPES.md` (so an agent has it on the machine running the work)
> and lives in the app source as `AUTHORING_DOC` in `src-tauri/src/recipes.rs`.
> Keep the copies in sync.

This is the complete reference for writing **recipes** (loops). It is
self-contained: everything you need to author a working loop — the file format,
every placeholder, and how a loop actually executes — is here. You do not need
the app's source code.

Each `*.yaml` file in a repo's recipes subfolder (`recipes/<repo>/`) is one
**recipe**: an ordered list of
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
  belongs to** (the one whose `recipes/<repo>/` subfolder it lives in), else the
  last-used repo from **Settings → Repositories**.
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
See [`experts.md`](experts.md) (scaffolded as **EXPERTS.md**) for the full expert +
memory model and a worked "create the experts via MCP" example.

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
          3) Write the file list to .loop/scope.txt and the plan to .loop/artifacts/plan.md
             (it shows in the session's Artifacts tab). No code.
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
          if [ -f .loop/scope.txt ]; then
            git diff --name-only | sort -u > .loop/_changed.txt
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
          if [ -f .loop/scope.txt ]; then
            git diff --name-only | sort -u > .loop/_changed.txt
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
