# Loop Harness

A cross-platform desktop app that runs an **agentic software-development loop**. You define
**recipes** — ordered phases of deterministic gates and AI agent steps — and the harness drives
an AI coding agent through them, retrying against your gates until they pass. Every run is a
tracked **session** with live logs, git diffs, cost, and crash-resume. Drive it from the UI or
from **Claude Code** via the built-in MCP server.

**Key constraint — subscription billing.** The agent is the installed `claude` CLI, run headless.
The app strips `ANTHROPIC_API_KEY` from the child process so runs bill against your Claude
subscription/enterprise login, **not** API pricing. No API key is ever used.

- **Stack:** Tauri 2 (Rust core) · React + TypeScript + Vite · SQLite (bundled) · shells out to `git`.
- **Platforms:** macOS + Windows (Linux buildable, untested). Dev happens on macOS; Windows
  installers are built in CI.

New here? Start with the [product overview](docs/PRODUCT.md) for what it is and how it feels to use.

---

## Install (Windows)

Download the latest installer from the repo's **Releases** → `vX.Y.Z`:
- `loop-harness_X.Y.Z_x64-setup.exe` (NSIS, lighter) or `loop-harness_X.Y.Z_x64_en-US.msi` (MSI).

The installers are **unsigned**, so Windows SmartScreen shows "unknown publisher" → **More info →
Run anyway**. Or [build from source](#develop--build-from-source).

### Updates

From **v0.4.0** onward the app **updates itself**: it checks on launch (and via
**Settings → Updates → Check for updates**) and, when a newer signed release is
out, shows an **"Update available"** banner → **Install & restart**. Downloads are
verified against the app's updater public key, so a compromised host can't push a
bad build. Your data (DB, loops, sessions, worktrees, settings) is preserved
across updates. (The one manual step is the **first** updater-enabled install —
v0.3.0 predates the updater, so grab v0.4.0 from Releases once; after that it's
automatic.)

### Runtime prerequisites (on the machine that runs the work)

The harness orchestrates other tools — they must be present:

- **`claude` CLI**, installed and logged in (`claude login`). This is how it bills your subscription.
- **`git`** on `PATH`.
- Your project's **toolchain** for the gates (e.g. Node/npm, or **JDK + Maven** for the Java recipe).

The app creates its own database and folders on first launch — nothing to provision.

---

## Develop / build from source

The dev environment is a **Nix flake + direnv** (pinned Rust 1.100, Node 22, Tauri CLI, platform
webview deps) — no global installs:

```sh
direnv allow          # or: nix develop
npm install
npm run tauri dev     # launch the app in dev
npm run tauri build   # bundle installers (run on the target OS; Windows → .msi + NSIS)
```

Without Nix: install Rust (stable; MSVC toolchain on Windows), Node 22, and your platform's
WebView/webkit deps, then run the same `npm` commands.

```sh
# backend tests
nix develop . --command cargo test --manifest-path src-tauri/Cargo.toml --lib
```

---

## First-run setup

1. Launch the app. The topbar shows your target repo and `claude` status; a **setup banner**
   appears until the essentials are configured.
2. Open **Settings**:
   - **Repositories** — register one or more local git repos. Each session runs in an isolated
     git **worktree** cut from its repo, so parallel runs never collide. Loops, knowledge and
     experts are scoped **per repo**; the session picker preselects your last-used one.
   - **Recipes folder** — where recipe files live, in per-repo subfolders (`recipes/<repo>/*.yaml`).
   - **Worktree folder** — where per-session worktrees are created (blank = `<app-data>/worktrees`); point it at a fast local disk for large repos. Deleting a session removes its worktree + on-disk logs; a finished session can also have its worktree removed from the detail view.
   - **Editor command** — used by "Open in editor" (`code`, `cursor`, `subl`, …).
   - **Crash recovery** — auto-resume interrupted sessions on launch (on by default).
   - **GitLab** — connect a token (stored in the OS keychain, never in the DB) for the MR gate.
   - **Control from Claude Code (MCP)** — enable + port (default `4319`); shows the connect command.
   - **Appearance** — light / dark.
3. Open **Repos**, pick a repo, and on its **Loops** tab click **"Write docs + example"** to
   scaffold `RECIPES.md`, `EXPERTS.md`, and example recipes (`implement-an-issue.yaml`,
   `babysit-mr.yaml`, `advanced-issue-java.yaml`, and `artifacts-demo.yaml` — a no-agent run that
   fills the Artifacts tab with one of every type) into that repo's subfolder.
4. On **Sessions**, hit **＋ New**, pick the repo + loop, type the task, and **Start**. Watch it on
   the dashboard (Blocked / Running / Recent, each tagged with its repo); drill into any session for
   live logs, the diff, and Resume / Continue / Stop.

---

## Concepts

- **Repo** — a registered local git checkout. Loops, knowledge and experts are scoped **per repo**;
  the **Sessions** view spans every repo, while the **Repos** view is the per-repo workspace.
- **Session** — one execution of a loop (or a free Claude-Code chat), against one repo. Persists
  logs, the git diff, cost/tokens, and status; survives app restarts and can be resumed mid-loop.
- **Loop (recipe)** — a YAML file in `recipes/<repo>/`: ordered **phases**. A plain phase runs its
  steps once; a `loop:` phase repeats until its **gate** passes (or a budget trips). Steps are
  **agent** steps (a role + prompt), **gate** steps (a shell command, or a GitLab-MR check), or
  **wait** checkpoints.
- **Expert** — a reusable agent persona (system prompt + persistent **memory**), belonging to a
  repo. A recipe role whose id matches the expert's **role id** inherits its prompt and memory;
  two repos can each define their own `coder`, `reviewer`, etc.
- **Knowledge** — per-repo memory, retrieved and injected into agent prompts.

---

## Recipes

YAML. The **complete, self-contained** authoring reference —  every placeholder,
how a loop executes (worktree per session, which shell runs gates, `allow:`
scoping) — lives in [`docs/authoring-loops.md`](docs/authoring-loops.md), and the
same text is scaffolded into your recipes folder as **`RECIPES.md`** so the agent
has it on the machine that runs the work. Shape:

```yaml
name: Implement an issue
# working_dir: /path/to/repo        # optional override; defaults to the loop's repo
test: npm test                       # default command for `gate: tests`

roles:
  - id: coder
    system: You are a careful engineer. Make the smallest correct change.
    model: sonnet                    # optional per-role model
    permission: acceptEdits          # default | acceptEdits | plan | bypassPermissions
    allow: [Bash, Read, Edit, mcp__gitlab]   # tools allowed in headless runs

phases:
  - name: Plan
    steps:
      - role: planner
        prompt: Restate {{task}} as acceptance criteria. No code.
  - name: Approve
    steps:
      - wait: Review the plan, then continue.     # human checkpoint
  - name: Implement
    loop:
      max: 8
      cost: 8.0                      # budget caps that also end the loop
      feedback: "Tests failed:\n{{gate_output}}\nFix it."
    steps:
      - role: coder
        prompt: Implement the plan for {{task}}.
      - gate: tests                  # repeats until this passes
```

- **Gates:** `gate: <shell command>` (or `gate: tests` for the `test:` default), or an external
  **`gitlab_mr:`** gate that polls an MR's pipeline/threads until green.
- **Budget caps** on a loop: `max` (iterations), `cost` (USD), `tokens`, `timeout` (seconds).
- **Placeholders:** `{{task}}` (the issue), `{{gate_output}}` (failing gate output for feedback),
  `{{guidance}}` (text you type at a `wait` checkpoint).
- **MCP tools:** agents inherit the MCP servers configured in your **Claude settings** (e.g.
  GitLab, Sourcegraph); allow-list their tools per role (`mcp__gitlab`, `mcp__sourcegraph`).

`advanced-issue-java.yaml` is a hardened example for a large legacy **Java/Maven + TestNG**
monolith: deterministic **scope-guard** gate (diff ⊆ an approved file list), generator vs
skeptical evaluator on **different models**, tiered tests (fast per-issue suite in the loop; the
full suite deferred to CI), and human checkpoints.

---

## Control from Claude Code (MCP)

The app hosts a localhost MCP server while open. Register it with Claude Code:

```sh
claude mcp add --transport http loop-harness http://127.0.0.1:4319/mcp
```

Then, from Claude Code, you can drive the harness. Tools:

- **Loops:** `loops_list`, `loops_get`, `loops_save` (create/improve a recipe), `loops_delete`
- **Sessions:** `sessions_start` (pass `repo` — label or path — when the same loop name exists in
  more than one repo), `sessions_list`, `sessions_get` (progress + log tail), `sessions_continue`,
  `sessions_stop`, `sessions_resume`
- **Experts:** `experts_list`, `experts_save`, `experts_delete`
- **Knowledge:** `knowledge_add`, `knowledge_list` (seed/grow an expert's or project's memory)
- **MCP:** `mcp_servers_list` (the server names a role's `mcp:` can select)

Full expert + memory model and a worked "create the experts via MCP" example:
[`docs/experts.md`](docs/experts.md) (scaffolded into your recipes folder as `EXPERTS.md`).

Whatever you trigger shows up live in the app's Sessions dashboard. Bound to `127.0.0.1` only
(no auth); the app must be running.

> Two MCP directions, don't confuse them: **this** server lets Claude Code *control* loop-harness;
> separately, the recipe **agents** consume MCP servers from your Claude settings (GitLab,
> Sourcegraph) to *act on your codebase*.

### Set up a loop from Claude Code — initial prompt

With the MCP server connected (above), paste this into Claude Code to have it
build an advanced, hardened loop for the current repo. It reads the format from
the scaffolded `RECIPES.md`, uses the shipped `advanced-issue-java.yaml` as a
template, and **asks you** for the project-specific facts instead of guessing:

```text
You have the `loop-harness` MCP server connected. Set up an advanced development
loop for THIS repository. Work in these steps:

1. Read the format reference first: open the `RECIPES.md` file in my recipes
   folder (it is the complete authoring reference — placeholders, how loops run,
   `allow:` scoping, that gates run in bash and that state passes between steps
   via files in the worktree, not variables). Then call `loops_get` with name
   `advanced-issue-java` to read the template recipe. If that returns nothing,
   stop and tell me to click "Write docs + example" on the repo's Loops tab (under **Repos**) first.

2. Ask me — do not guess — for: the repo path; the build/test tool and commands
   (e.g. Maven/Gradle/npm); how to run a *targeted subset* of tests for one
   issue; and which two models to use (coder vs. the skeptical reviewer — they
   must differ).

3. Create a recipe tailored to this repo with `loops_save`, named `<repo>-issue`,
   based on the advanced template:
   - phases: scope & plan (plan-mode role) -> approve (wait checkpoint) -> build a
     per-issue focused test set -> implement loop, gated by a bash **scope-guard**
     (git diff stays within an approved `.loop/scope.txt`) + build + the targeted
     tests, with `max` and `cost` caps -> skeptic review on the OTHER model ->
     document -> final wait checkpoint.
   - write all gates in bash; pass state between steps through files in the
     worktree (agents can't set variables).
   - defer the full/slow test suite to CI via the `gitlab_mr` gate / `babysit-mr`.

4. Create the experts the recipe references with `experts_save` (ids
   `monolith-coder`, `skeptic-reviewer`, `test-router`) with concise system
   prompts, and tell me which conventions/landmines to seed into their memory
   with `knowledge_add` (expert memory = judgment; code facts come from
   Sourcegraph/grep at run time).

5. Re-read the recipe with `loops_get` to confirm it parses, then summarize what
   you created and what I still have to do myself: user-scope the gitlab /
   sourcegraph MCP servers (`claude mcp add -s user ...`), allow-list their tools
   on the roles, and seed the expert memories.
```

---

## GitLab + MR babysitting

Connect a project access token in **Settings → GitLab** (kept in the OS keychain). The
**`gitlab_mr`** gate polls a merge request's head pipeline (and, by default, unresolved review
threads) until it's green; wrap it in a `loop:` with an agent fix-and-push step to babysit an MR to
mergeable. `babysit-mr.yaml` is scaffolded for exactly this.

---

## Releasing

Push a version tag → GitHub Actions ([`.github/workflows/release.yml`](.github/workflows/release.yml))
builds the Windows `.msi` + NSIS installers and attaches them to a **draft** GitHub Release.

```sh
# bump version in src-tauri/tauri.conf.json, src-tauri/Cargo.toml, package.json first
git tag v0.2.0 && git push origin v0.2.0
```

It runs **only on `v*` tags**, never on normal pushes.

---

## Architecture

- **Rust core (Tauri 2 + tokio):** command executor with live stdout/stderr streaming; the loop
  engine (retry children until a gate passes, with `--resume` feedback and budget termination);
  session + SQLite persistence (crash-safe, fine-grained resume); git worktree isolation; the agent
  driver (spawns `claude` headless, strips `ANTHROPIC_API_KEY`); the localhost MCP server; a GitLab
  client; and an OS keep-awake assertion during runs.
- **Frontend:** React + TypeScript + Vite.
- **Storage:** bundled SQLite in the per-user app-data dir (created + migrated on first launch);
  large logs/diffs on disk under `sessions/<id>/`; GitLab token in the OS keychain.

### Repo layout

```
src/                     React UI (App.tsx shell, SessionsHome, SessionsView, …, icons.tsx)
src-tauri/src/
  run.rs                 loop engine + session driver + MCP wiring
  executor.rs            shell command execution + success criteria
  agent.rs               claude CLI driver (subscription billing)
  session.rs  db.rs      persistence + migrations
  mcp.rs                 localhost MCP server
  gitlab.rs              GitLab client + mr-gate poller
  recipes.rs  recipe_yaml.rs   YAML recipes + scaffolded docs/examples
  experts.rs  knowledge.rs     personas + project memory
  model.rs               pipeline/step/gate data model
docs/                    authoring-loops.md + experts.md (full references, synced to scaffolded RECIPES.md/EXPERTS.md)
design/                  redesign spec (BEAUTIFY.md) + static HTML mockups
.github/workflows/       release build (Windows)
flake.nix .envrc         Nix dev shell + direnv
```

---

## License

Copyright © The loop-harness authors.

Licensed under the **GNU Affero General Public License v3.0** (AGPL-3.0) — see
[`LICENSE`](LICENSE). In short: you may use, modify, and redistribute this
software, but any modified version you distribute **or offer to others over a
network** must also be released under the AGPL and make its complete source
available.
