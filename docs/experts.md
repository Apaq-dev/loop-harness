# Loop Harness — experts & knowledge reference

> This is the canonical copy. The same text is scaffolded into your recipes
> folder as `EXPERTS.md` (so an agent has it on the machine running the work) and
> lives in the app source as `EXPERTS_DOC` in `src-tauri/src/recipes.rs`. Keep the
> copies in sync.

An **expert** is a reusable agent persona: a saved system prompt plus accumulating
**memory**. When a recipe role's `id` matches an expert's **role id** (in the same
repo), that expert's prompt and its most relevant memory are injected into the
agent for that step. Experts keep durable judgment (conventions, landmines, review
standards) out of recipes and reusable across them. Experts are **scoped per repo**
— two repos can each define their own `coder`. This reference is self-contained —
everything needed to create and seed experts, especially **via the MCP tools**, is here.

## The one binding: role_id == recipe role id
The *only* link between an expert and a recipe is the **role id**. Set the expert's
`role_id` to the recipe role id it should back (e.g. `monolith-coder`), within the
right repo. The expert also has an opaque surrogate `id` (memory is keyed by it)
that the app assigns — you don't set it. Nothing else connects an expert to a recipe.

## The expert record (fields)
- `role_id` — the binding key; set it to the recipe role id. Unique per repo; upserts on (repo, role_id).
- `id` — an opaque surrogate key assigned by the app (memory is stored under it). Leave empty when creating.
- `repo_id` — the repo this expert belongs to (set from the repo workspace / MCP `repo`).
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
scores by where the step prompt's words hit it: **+3** for a word in the `title`,
**+2** in `tags`, **+1** in `body` (case-insensitive), summed, then **divided by
√(entry length)** so a short precise note isn't buried by a long one, then ×
`weight`. Only words of **3+ characters** count, and a small stop-word list
(the, and, for, use, set, add, how…) is ignored. The top ~6 entries with score > 0
are injected each step as `- [kind] title: body`. Practical consequences:
- **Put the trigger word in the `title`** (3× a body hit); `tags` are 2×.
- **Two-letter words never match** (e.g. "db", "id") — spell them out.
- **`weight`** multiplies the normalized score; raise it to pin must-apply rules.
- A note about Liquibase that never contains "changelog"/"migration" won't surface
  on a changelog task — write memory with the words that will appear in tasks.

## What the agent actually receives
For a step whose role matches an expert, the `--append-system-prompt` is assembled
additively (nothing replaces the role's own prompt), in this order:
1. the recipe role's `system` (if any), then
2. up to ~5 relevant **project** knowledge entries (see below), then
3. `# Expert: <name>` + the expert's `system_prompt` + its top-6 relevant memory.

## Project knowledge vs expert memory
The same store also holds **project** knowledge, keyed by a *project* rather than an
expert, injected into every step regardless of role. At run time the project key is
the session's **repo path** (not the literal string `default`) — so a memory added
under `project: "default"` will **not** be retrieved in a real repo session. To make
project knowledge fire, add it under the repo (the app's repo workspace does this),
or just prefer **expert** memory: `knowledge_add` with `expert` + `repo` keys it to
the expert's stable id, which reliably matches the role at run time.

## Doing it all from Claude Code (MCP)
With the loop-harness MCP server connected, these tools manage experts + memory —
no app UI needed. Experts are **per repo**; pass `repo` (a registered repo's label
or path) — it defaults to the sole repo when you only have one.

- `experts_list` — args: `repo` (optional). Lists experts; shows each one's **role
  id**, and its surrogate **id** (needed for `experts_delete`).
- `experts_save` — create/update an expert in a repo. Args: `name` (required), `id`
  (**the recipe role id it backs**, e.g. `monolith-coder`), `repo`, `system_prompt`,
  `model`, `permission` (`default|acceptEdits|plan|bypassPermissions`), `domain`,
  `mcp` (default server names a role inherits). Upserts on (repo, role id).
- `experts_delete` — args: `id` (the role id, + `repo` to disambiguate — or the
  surrogate id from `experts_list`). Memory rows are left behind, reusable if it returns.
- `knowledge_add` — add one memory entry. Args: `title` (required), `body`
  (required), then either `expert` (a **role id**) + `repo` to attach it to that
  expert's memory (create the expert first), **or** `project`. `kind`
  (`convention|fix|pitfall|pref`), `tags` (comma-separated), `weight` (number,
  default 1.0 — raise to pin a must-apply rule).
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
