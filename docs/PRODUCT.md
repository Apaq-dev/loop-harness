# Loop Harness — Product Overview

A cross-platform desktop app that runs an **agentic software-development loop**. You describe
the work as a **recipe** — ordered phases of deterministic gates and AI agent steps — and the
harness drives an AI coding agent through them, retrying against your gates until they pass.
Every run is a tracked **session** with live logs, git diffs, cost, and crash-resume.

> This is the product-level tour. For the how-to depth see the
> [recipe authoring reference](authoring-loops.md) and the
> [experts & knowledge reference](experts.md); for install/build/architecture see the
> [README](../README.md).

---

## Who it's for

Engineers who want to hand an AI coding agent a **bounded, repeatable job** — implement an issue,
fix a failing suite, babysit an MR to green — and have it grind against real gates (build, tests,
review, CI) with a human in the loop at the moments that matter, rather than babysitting a chat.

It shines when you want to:

- run the **same quality bar** every time (a recipe encodes your plan → implement → review → verify flow),
- run **many jobs at once**, each isolated, and watch them from one dashboard,
- keep a **human checkpoint** where judgment is needed, without giving up automation everywhere else.

---

## The core idea: the loop

A recipe is a list of **phases**. A plain phase runs its steps once. A `loop:` phase repeats its
steps until its **gate** passes — or a budget trips (iterations, cost, tokens, time). On each retry
the agent is resumed with the failing gate's output as feedback, so it converges toward green:

```
loop until gate passes (or budget trips):
    run agent step(s)          # edits code in an isolated worktree
    run gate                   # build / tests / a scope check / CI
    if pass → done
    else     → resume the agent with the gate output and try again
```

This is the whole product in one paragraph: **deterministic gates keep an AI agent honest**, and
the harness owns the retry loop, the isolation, and the record.

---

## Key concepts

| Concept | What it is |
| --- | --- |
| **Repo** | A registered local git checkout. Loops, knowledge and experts are scoped **per repo**; **Sessions** spans all repos, **Repos** is the per-repo workspace. |
| **Session** | One execution of a recipe against one repo (or a free chat). Persists logs, git diff, cost/tokens, status; survives restarts; resumable mid-loop. |
| **Recipe (loop)** | A YAML file in `recipes/<repo>/`: ordered **phases** of **agent**, **gate**, and **wait** steps. Belongs to a repo. |
| **Gate** | A pass/fail check — a shell command (e.g. `npm test`), or an external GitLab-MR check that polls the pipeline + review threads. |
| **Checkpoint (`wait`)** | A human pause point inside a recipe. |
| **Expert** | A reusable agent persona (system prompt + persistent memory), belonging to a repo; a recipe role inherits it by matching its **role id**. Two repos can each have their own `coder`. |
| **Knowledge** | Per-repo memory, retrieved and injected into agent prompts. |
| **Worktree** | Each session runs in its own git worktree + branch (cut from its repo), so concurrent runs never collide. |

---

## Working across repos

**Sessions** is a global monitor: every run across every repo, each card tagged with its repo,
searchable and counted ("· N repos"). **Repos** is where you manage a repo's own **loops**,
**knowledge** and **experts** — pick a repo, then its Loops / Knowledge / Experts tabs. Register
repos in **Settings**; starting a new session picks the repo (preselecting your last-used) and
filters the loop list to it. A loop lives in `recipes/<repo>/` and runs against its own repo.

## The session experience

Open a session and you see **where it is right now**:

- **Live feed** — the agent's streaming reasoning, each tool call with its main input
  (`Bash: npm test`, `Edit: src/auth.ts`, `Grep: "login" in src/`), and tool results with errors
  highlighted. A **Compact / Detailed** toggle hides verbose result detail on long runs.
- **Tabbed detail** — *Steps* (the loop graph + the selected step's logs), *Changes* (the git
  diff), *Artifacts* (files a step emitted — reports, charts, HTML), *Metrics*, and *Config*
  (the exact recipe snapshot the run used).
- **Titles & search** — give a session a human title (or let a run set one via `.loop/title.txt`);
  the list shows `title · task` with a repo pill, and a search box filters by title, task, branch,
  or repo.

Everything is on disk, so sessions survive a restart; a run interrupted by a crash is marked and
can be **resumed mid-loop** with its agent threads and budget intact.

---

## Checkpoints: review without losing flow

When a recipe hits a `wait`, the run pauses and the session is flagged **"needs you."** Instead of
a one-shot feedback box, you get an **embedded, terminal-style chat with the paused agent** in its
own worktree:

- Type to the agent and it **replies and edits files live** (it resumes the same session it was
  running, so it keeps full context).
- Iterate until you're happy, then **✓ Approve & continue** resumes the loop, or **■ Stop** ends
  the run.
- The checkpoint message the recipe author wrote appears as the first line; the transcript renders
  like a console (colored `⏺` bullets for the agent's text and tool calls, `⎿` for results).

This turns "review the plan, then continue" into a real conversation with the thing that did the
work.

---

## Drive it from Claude Code (MCP)

While the app is open it hosts a localhost **MCP server**, so Claude Code can run the harness as a
tool: list/save recipes, start and steer sessions, continue a checkpoint, and read a session's
facts. This makes "set up and kick off a loop" itself an agent-drivable task.

```sh
claude mcp add --transport http loop-harness http://127.0.0.1:4319/mcp
```

### Session facts for your steps

A step can read its own session's facts without touching the app's internals. Every gate/agent
step gets `LOOP_SESSION_ID`, `LOOP_STEP_NAME`, `LOOP_ROUND`, and `LOOP_APP_DIR` in its
environment, and the harness writes **`.loop/session.json`** in the worktree (refreshed after each
step) with the session's status, cost/tokens, every step run, and the checkpoint history. The
`sessions_facts(id)` MCP tool returns the same JSON for driving a session from outside. One builder
feeds both, so the file and the tool never drift — and the DB stays the single source of truth.

---

## Running many jobs at once

The harness runs sessions concurrently, each in its own worktree + branch, with a `max_parallel`
cap. A batch launcher fans a chosen recipe out across many issues, and a **fleet dashboard** shows
every running/queued session and the step it's on — so you can watch a dozen jobs without losing
track of any one. The machine is kept awake for the duration of a run (lid-close sleep aside).

---

## Billing: your subscription, not API pricing

The agent is the installed **`claude` CLI**, run headless. The app strips `ANTHROPIC_API_KEY` from
the child process, so runs bill against your Claude subscription/enterprise login — **no API key is
ever used**. This is a deliberate core constraint, not an option.

---

## Staying current

From **v0.4.0** the app updates itself: it checks on launch (and via **Settings → Updates**) and,
when a newer **signed** release is out, offers **Install & restart**. Downloads are verified against
the app's updater key, and your data (database, recipes, sessions, worktrees, settings) is preserved
across updates.

---

## Where to go next

- **Author a recipe:** [`docs/authoring-loops.md`](authoring-loops.md) — every placeholder, how a
  loop executes, worktree + `allow:` scoping, the reserved `.loop/` files.
- **Reusable personas & memory:** [`docs/experts.md`](experts.md).
- **Install, build, architecture, MCP setup:** [README](../README.md).
