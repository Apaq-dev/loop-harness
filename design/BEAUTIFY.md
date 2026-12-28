# Loop Harness — Beautify (visual redesign proposal)

A drop-in refresh of the app **chrome**. It keeps every existing class name and CSS
custom property in `src/App.css`, so applying it is mostly a matter of swapping the
values in `:root` and `[data-theme="dark"]`, plus a handful of small component tweaks
(all noted at the end). No structural/JSX changes required.

**Design intent:** a refined developer tool — clarity, density, and one restrained
accent. Keep the Companion's cyber flavor as a *local* treat, not the global chrome.

---

## 1. Color palette (drop-in — same variable names)

### Accent — why indigo-violet
The current accent is a generic cornflower blue (`#3b6fe0`). We move to a **restrained
indigo-violet**. Reasons:

- It reads "techie/pragmatic" (think modern IDE / terminal tooling) without the
  default-SaaS-blue feeling.
- It is a cousin of the Companion mini-game's neon violet/teal, so the whole app feels
  related — but desaturated for the chrome so it never shouts.
- Violet sits far from the status hues (green/amber/red), so "running = accent" never
  collides with "passed = green" or "blocked = amber". Good semantic separation.

Accent used sparingly: active rail item, primary button, focus ring, links, running chip.

### Neutrals — cool-tinted
Neutrals get a faint blue-gray tint (not pure gray). It makes surfaces feel crafted and
pairs with the violet accent. Dark theme deepens to a near-black blue (`#0d0f14`) with
genuinely layered panels so elevation reads.

### Light theme (`:root`)

| Variable | Value | Role |
|---|---|---|
| `--bg` | `#fbfbfd` | app background (a hair off pure white) |
| `--panel` | `#f3f4f8` | rail / sidebar / statusbar |
| `--panel-hover` | `#e9ebf2` | hover fill |
| `--panel-sel` | `#e8e8fb` | selected row (tinted to accent) |
| `--card` | `#ffffff` | cards / inputs surface |
| `--border` | `#e7e8ef` | hairline borders |
| `--border-strong` | `#d3d6e0` | input / divider borders |
| `--text` | `#191b22` | primary text |
| `--text-muted` | `#646b7c` | secondary |
| `--text-faint` | `#9aa0ad` | tertiary / timestamps |
| `--accent` | `#5b5bd6` | indigo-violet |
| `--accent-weak` | `#ececfb` | accent tint fill |
| `--accent-text` | `#4a46c4` | accent text (AA on white) |
| `--ok` / `--ok-bg` | `#117a43` / `#e3f5ea` | passed / completed |
| `--fail` / `--fail-bg` | `#c23030` / `#fdecec` | failed / stalled |
| `--warn` / `--warn-bg` | `#8a6212` / `#fbf0d2` | running accent / caution |
| `--amber` / `--amber-bg` | `#8a5712` / `#fbead0` | blocked — needs you |
| `--neutral` / `--neutral-bg` | `#5c6272` / `#edeef3` | skipped / cancelled / default |
| `--info` / `--info-bg` | `#4a46c4` / `#ececfb` | loop badge (aligns to accent) |
| `--purple` / `--purple-bg` | `#7a3bbf` / `#f2e9fc` | agent / chat badge |
| `--teal` / `--teal-bg` | `#0e6b6b` / `#def2f2` | parallel |
| `--code-bg` / `--code-text` | `#14161f` / `#d8deea` | logs / diffs |

### Dark theme (`[data-theme="dark"]`)

| Variable | Value | Role |
|---|---|---|
| `--bg` | `#0d0f14` | near-black, slight blue |
| `--panel` | `#14171f` | rail / sidebar |
| `--panel-hover` | `#1c2029` | hover |
| `--panel-sel` | `#221f3a` | selected (accent-tinted) |
| `--card` | `#151822` | cards |
| `--border` | `#242836` | hairline |
| `--border-strong` | `#333848` | stronger divider |
| `--text` | `#e7eaf1` | primary |
| `--text-muted` | `#9aa2b3` | secondary |
| `--text-faint` | `#646c7d` | tertiary |
| `--accent` | `#8b8bf0` | lightened violet for dark bg |
| `--accent-weak` | `#201f3c` | accent tint fill |
| `--accent-text` | `#aeadf7` | accent text (AA on dark) |
| `--ok` / `--ok-bg` | `#4fd19e` / `#102620` | passed |
| `--fail` / `--fail-bg` | `#ff6f6f` / `#2a1618` | failed / stalled |
| `--warn` / `--warn-bg` | `#e6b84a` / `#2a2410` | running / caution |
| `--amber` / `--amber-bg` | `#e6a65c` / `#2a1f10` | blocked |
| `--neutral` / `--neutral-bg` | `#9aa2b3` / `#1e222c` | default |
| `--info` / `--info-bg` | `#aeadf7` / `#201f3c` | loop badge |
| `--purple` / `--purple-bg` | `#c9a3f0` / `#241733` | agent / chat |
| `--teal` / `--teal-bg` | `#5fd0d0` / `#0f2626` | parallel |
| `--code-bg` / `--code-text` | `#0a0c12` / `#cdd6e4` | logs |

### Elevation / shadow (keep the var names)
- Light `--shadow-sm`: `0 1px 2px rgba(20,22,40,0.06)`
- Light `--shadow`: `0 1px 2px rgba(20,22,40,0.05), 0 4px 12px -4px rgba(20,22,40,0.10)`
  (slightly softer+wider so hovered cards lift convincingly)
- Dark `--shadow-sm`: `0 1px 2px rgba(0,0,0,0.5)`
- Dark `--shadow`: `0 2px 10px -2px rgba(0,0,0,0.6)`

---

## 2. Typography

Keep the stacks; they are already good. Load **Inter** (via `@fontsource` or the existing
font link) and prefer **JetBrains Mono** for code if available, falling back to the current
system mono.

```
--font: "Inter", system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
--mono: "JetBrains Mono", ui-monospace, SFMono-Regular, "SF Mono", Menlo, Consolas, monospace;
```

Enable Inter's tabular numbers so costs/ages/counts don't jitter:
add `font-feature-settings: "tnum" 1, "cv11" 1;` to `html` (the `cv11` feature gives Inter
a single-storey a — a subtle, techie touch). Code surfaces: `font-feature-settings: "liga" 0;`.

**Scale (unchanged sizes, tightened weights):**

| Token | Size / weight | Use |
|---|---|---|
| h1 | 19px / 700, `-0.01em` | screen title |
| topbar-title | 15px / 650 | shell title |
| h2 | 15px / 600 | section |
| h3 | 12px / 700, uppercase, `0.06em` | group headers (Blocked/Running/Recent) |
| body | 14px / 400 | base (`html` stays 14px) |
| card title | 14px / 600, 1.35 | session name |
| meta / chip | 11.5–12px / 600 | chips, metadata |
| rail label | 10px / 600, `0.02em` | nav labels |
| mono | 12px | logs, repo chip, ids |

Letter-spacing on the all-caps group headers goes `0.04em → 0.06em` — reads more
deliberate at that small size.

---

## 3. Spacing, radius, borders

- **Spacing** stays on a 2 / 4 / 6 / 8 / 12 / 18 / 22 grid (already in use) — good.
- **Radius:** soften one notch for a friendlier-but-still-pragmatic feel.
  `--radius: 10px` (was 9), `--radius-sm: 7px` (was 6), `--pill: 999px` (unchanged).
- **Borders:** hairline `1px solid var(--border)` everywhere; use `--border-strong` only for
  inputs and structural dividers. In dark mode borders are the primary way elevation reads —
  keep them one step lighter than the surface they sit on (already handled by the token values).
- **Focus ring:** `box-shadow: 0 0 0 3px var(--accent-weak)` + `border-color: var(--accent)`
  (already defined — just inherits the new accent).

---

## 4. Component treatments
All implementable with existing class names + the new variables.

### Rail (`.rail`, `.rail-btn`, `.rail-brand`, `.rail-badge`)
- **Brand "LH":** keep mono, accent-text color. Optional: wrap in a 28×28 rounded-square
  tile with `background: var(--accent-weak)` for a tiny logo mark (pure CSS, see mockup).
- **Active item (`.on`):** `background: var(--accent-weak); color: var(--accent-text)` plus a
  **2px accent bar** on the left edge via a `::before` (makes the active nav unmistakable).
  Mockups show it; needs a few lines of CSS on `.rail-btn.on::before` (new, additive).
- **Hover:** `background: var(--panel-hover)` (unchanged).
- **Badges:** recolor to tokens — `.rail-badge.wait { background: var(--amber) }`,
  `.rail-badge.run { background: var(--accent) }` (was hard-coded `#e3a008` / fallback).

### Topbar (`.topbar`, `.topbar-title`, `.repochip`, `.claudestat`)
- Background `var(--bg)`, bottom hairline — unchanged. Title weight 650.
- **`.repochip`:** keep mono. Give the folder a tiny accent icon color; on hover raise to
  `--text`. The `.bad` variant uses `--fail-bg/--fail`.
- **`.claudestat`:** pill; `ok` uses `--ok-bg/--ok`, `bad` uses `--fail-bg/--fail`. Add a 6px
  status dot before the text (pure CSS `::before`) for an at-a-glance health read.
- **`.topbar-new`:** promote to the **primary button** style (see Buttons).

### Session cards (`.scard`, `.scard-waiting`, `.scard-active`)
- Surface `--card`, hairline border, `--shadow-sm` at rest; hover lifts to `--shadow` +
  `translateY(-1px)` + `border-color: var(--accent)` (already there — now violet).
- **Blocked (`.scard-waiting`):** currently a full accent ring. Re-key it to the *amber*
  "needs-you" semantic so blocked ≠ running: left 3px amber bar (`::before`) + subtle
  `--amber-bg` wash in the header, border `--border`. (Needs swapping the two declarations;
  additive-friendly.) This makes the "Blocked — needs you" group pop without a loud glow.
- **Running (`.scard-active`):** keep the pulsing dot, but tint the dot and ring to `--warn`
  (amber), reserving the violet accent purely for *interactive* emphasis. Dot pulse unchanged.
- **Badge row:** `loop` badge uses `--info` (now accent-aligned), `chat` uses `--purple`.
- **Title:** 2-line clamp (unchanged). **Meta:** `--text-faint`, tabular nums; put a thin dot
  `·` separator (already in JSX).

### Compact rows (`.srow`, `.srow-status`, …)
- At rest: transparent; hover `--panel-hover` + hairline border (unchanged).
- `.srow-status` chip fixed width 92px, centered (unchanged) — now benefits from tuned chips.
- Add a 2px colored left accent on hover via `border-left-color` matching status, optional.

### Status chips (`.chip-*`)
Semantic mapping (final):

| State | Class | Tokens |
|---|---|---|
| running | `.chip-running` | `--warn-bg` / `--warn` (amber — "in motion") |
| blocked | `.chip-waiting` | `--amber-bg` / `--amber` |
| stalled | `.chip-interrupted` | `--fail-bg` / `--fail` |
| passed / done | `.chip-passed`, `.chip-completed` | `--ok-bg` / `--ok` |
| failed | `.chip-failed` | `--fail-bg` / `--fail` |
| skipped / cancelled | `.chip-skipped`, `.chip-cancelled` | `--neutral-bg` / `--neutral` |

> Note: today `.chip-running` uses the *accent*. Moving "running" to amber (matching the
> pulsing dot) and keeping the **accent exclusively for interaction** is the single biggest
> cohesion win. This is a one-line change to `.chip-running`. If you prefer to keep running
> on the accent, the palette still works — just less semantically separated.

Chips: `font-weight: 600`, `11.5px`, `2px 9px`, pill radius, tabular nums. Optionally add a
6px leading dot to each chip (`::before`) colored by `currentColor` for a status-light feel.

### Buttons
- **Primary** (`.topbar-new`, `.qs-start`, Continue/Resume/Start): solid accent.
  `background: var(--accent); color: #fff; border-color: transparent;` hover darken ~6%
  (`filter: brightness(0.94)`), active `translateY(0.5px)`. Shadow `--shadow-sm`.
  Needs a small additive rule (e.g. `.topbar-new, .qs-start { … }`) — these classes exist.
- **Secondary / default `button`:** keep current outline style, but hover should go
  `border-color: var(--accent); color: var(--accent-text); background: var(--panel-hover)`
  (already defined — inherits the new accent).
- **Icon button (`.iconbtn`):** ghost; hover `--panel-hover` + `--text`. Unchanged.
- **Segmented (`.qs-modes` / `.qs-mode`):** active segment `--accent-weak` / `--accent-text`
  (unchanged, inherits new accent).
- **Filter pills (`.fbtn`):** `.on` → `--accent-weak` fill, `--accent` border, `--accent-text`.

### Inputs (`input, select, textarea`, `.field`)
- Surface `--card` (light) / `--bg` (dark), `--border-strong` border, `--radius-sm`.
- Focus: accent border + 3px `--accent-weak` ring (already defined).
- Field labels: 11px, 600, uppercase, `0.04em`, `--text-muted` (unchanged).
- The quick-start task box (`.qs-task`) gets the same focus ring — now violet.

### Setup banner (`.setupbanner`)
- Re-key to amber tokens instead of hard-coded hex so it tracks the theme:
  light `background: var(--amber-bg); color: var(--amber); border-bottom: 1px solid` a tint;
  dark already overridden. Add a left 3px amber bar for "attention, not error". The alert
  icon inherits `currentColor`. (Small change; the hard-coded hex becomes token-based.)

### Badges (`.badge`, `.step-*`)
Keep the step-type color coding; it now harmonizes because `--info`/`--purple`/`--teal`/
`--amber` are tuned against the violet accent. `loop → info`, `agent/pref → purple`,
`gate → amber`, `command/fix → ok`, `parallel → teal`, `pitfall → fail`.

### Loop graph dots (`.fdot.f-*`)
Inherit the status tokens; running dot stays amber-pulsing. No change needed beyond tokens.

---

## 5. What needs *new* CSS (all additive, optional)

Everything above is drop-in via token values except these small, additive rules (the mockups
demonstrate them — none require touching JSX):

1. `.rail-btn.on::before` — 2px accent bar on the active nav item.
2. A primary-button rule targeting `.topbar-new, .qs-start` (and optionally Continue/Resume).
3. `.scard-waiting` / `.scard-active` re-keying from accent-ring to amber left-bar + wash.
4. `.claudestat::before` / optional `.chip::before` — 6px status dot.
5. `.setupbanner` token-ization (replace the hard-coded `#fff7e6/#8a5a00/#f0dca0`).
6. Rail brand tile (`.rail-brand` wrapper) — optional cosmetic.
7. `html { font-feature-settings: "tnum" 1; }` for tabular numerals.

All of these degrade gracefully: skip any one and the app still looks like the new palette.

---

## 6. Mockups
- `mockups/shell.html` — rail + topbar + statusbar + empty body, light & dark side by side.
- `mockups/sessions.html` — Blocked / Running / Recent groups, cards **and** the compact-row
  variant, light & dark via a no-JS `data-theme` checkbox toggle.
- `mockups/new-session.html` — the New-session drill-down (task box + loop picker + Just chat).
- `mockups/session-detail.html` — the session drill-down (worktree bar, loop graph, step-run
  logs, collapsible diff, blocked continue banner).
- `mockups/loops.html` — the Loops panel (recipe list + folder controls + structured/JSON editor).
- `mockups/experts.html` — the Experts panel (persona list + edit form + memory).
- `mockups/knowledge.html` — the Knowledge panel (project selector + kind-badged entries + add form).
- `mockups/settings.html` — the Settings panel (repo/recipes/editor/MCP/GitLab/agent).
- `mockups/index.html` — links to all eight.

Open any file in a browser; no build, no dependencies.

---

## 7. Additional panels

Five new screens were mocked after the initial chrome pass. They reuse every existing token
and the shared `<style>` baseline verbatim; the treatments below are the only **new** component
conventions introduced. Two optional CSS vars were added for the diff viewer's add/del coloring
(see end). Everything else is composed from tokens already in §1.

### Two-pane panel layout (Loops, Experts, Knowledge)
A single additive grid, reused across the three list+editor panels:
`.view{display:grid;grid-template-columns:260–290px 1fr}` with a `.sidebar` on `--panel`
(hairline right border) and a scrolling `.main`. The sidebar list is `.plist > li`: at rest
transparent, hover `--panel-hover`, selected `--accent-weak` + a 35%-accent hairline border
(`color-mix(in srgb,var(--accent) 35%,transparent)`). This matches the rail's "selected = accent
tint" language one level deeper.

### Forms (`.field`, `.section`, inputs)
- **Field:** label is 11px / 600 / uppercase / `0.04em` / `--text-muted` (same as §4 Inputs),
  stacked over a full-width input. Inputs keep the §4 treatment: `--card` surface,
  `--border-strong`, `--radius-sm`, and the accent focus ring `0 0 0 3px var(--accent-weak)`.
- **Settings `.section` card:** each settings group is a `--card` panel (hairline, `--shadow-sm`,
  `--radius`) with an uppercase `h3` header, a `.desc` muted paragraph, then controls. Grouping
  the flat SettingsView into cards is the one structural nicety — it reads as discrete, scannable
  settings instead of a long scroll. Inline `<code>` in descriptions uses a `--panel-hover` chip.
- **Checkbox (`.inline`):** native checkbox tinted with `accent-color: var(--accent)`.

### Kind badges (`.badge.k-*`) and left-accented cards
Knowledge + Expert-memory entries reuse the step-type color mapping from §4, re-keyed to the
four knowledge kinds so the palette stays cohesive:

| Kind | Tokens | Card left-bar |
|---|---|---|
| `convention` | `--info-bg` / `--info` | `--info` |
| `fix` | `--ok-bg` / `--ok` | `--ok` |
| `pitfall` | `--fail-bg` / `--fail` | `--fail` |
| `pref` | `--purple-bg` / `--purple` | `--purple` |

Entry cards are standard `.card`s with a **3px colored left border** (`border-left:3px solid`)
keyed to the kind — the same device the sessions redesign uses for blocked/running, generalized.
Loop-editor step cards reuse this with the step-type colors (`agent → purple`, `command → ok`,
`gate → amber`, `loop → info`, `parallel → teal`). Tags render as small mono `--pill` chips on
`--panel-hover`.

### Step-run rows (session detail)
Collapsible rows inside the selected-step panel. Header is a flex row: type `.badge`, name,
mono `iter N` + `duration` in `--text-faint`, a status `.chip`, and a chevron caret. At rest the
row sits on `--bg` inside a hairline container; the header hovers to `--panel-hover`. Expanding
reveals a log tail in a `.runlog` block (`--code-bg` / `--code-text`, mono 11.5px) with a
top hairline separating it from the header. Log highlighting: dim meta in `#6b7589`, agent lines
in the accent, and the terminal `BLOCKED/gate` line in `--ok` green.

### Loop graph (session detail)
A styled static representation (the real app uses a draggable canvas). Nodes are 40px rounded
`--card` tiles with a lucide glyph; status keys the border+fill via tokens
(`ok → --ok`, `run → --warn`, `wait → --amber`, selected → accent ring `0 0 0 3px --accent-weak`).
Nodes connect with 2px `--border-strong` edges. A nested loop is wrapped in a dashed `--info`
container (`1.5px dashed`, faint `--info-bg` wash) with an uppercase `loop · iter n/n` caption —
echoing the `loop` badge color. The canvas sits on `--panel` with a faint dotted grid
(`radial-gradient` dots in a 40%-`--border` color), signaling "draggable surface".

### Diff viewer (`.diffsummary`, `.difffile`, `.diff`)
Mirrors `DiffView` in `SessionsView.tsx`:
- **Summary line:** "N files changed" (muted) + mono `+adds` / `−dels` in add/del colors +
  an "Open worktree in editor" ghost button.
- **Per-file row (`.difffile` > `.df-head`):** caret, mono `.df-path`, mono `+adds` / `−dels`,
  and a `↗` open-in-editor affordance; hover `--panel-hover`. Collapsed by default.
- **Expanded hunk (`.diff` > `.dl`):** mono block on `--code-bg`. Line classes:
  `.dl.add` (green text + 12%-green wash), `.dl.del` (red text + 12%-red wash),
  `.dl.hunk` (accent text + 10% wash for `@@` headers), `.dl.meta` (dim `#6b7589` for
  `diff`/`index` lines). The add/del hues are the only genuinely **new tokens**.

### Continue / "Blocked — needs you" banner (`.continuebanner`)
A full-width card re-keyed to the amber "needs-you" semantic (same as the sessions `scard-waiting`):
hairline + **3px amber left bar** + `--amber-bg` wash, an amber alert glyph, an amber-colored
title, a muted sub-line, and a primary "Continue →" action. Reserves amber for "attention, act on
this" and keeps the accent for the button only — consistent with §4.

### New CSS variables (additive, optional)
Only two, both scoped to the diff viewer and defaulting to the diff colors already hard-coded in
`SessionsView.tsx` (so nothing changes if they're omitted):

```
--diff-add: #3fb950;  /* dark: #4fd19e — matches --ok family */
--diff-del: #f85149;  /* dark: #ff6f6f — matches --fail family */
```

If you'd rather not add vars, the mockups degrade to the existing `#3fb950`/`#f85149` literals.
`--code-bg` / `--code-text` (already named in §1's palette table) are now actually consumed by the
`.runlog` / `.diff` / `.snapshot` surfaces in these mockups — no new var, just first use.
