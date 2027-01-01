import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { api, type ClaudeStatus, type GitlabStatus, type Repo } from "./api";

/**
 * Global settings. The repo is configured once here; every session worktrees
 * off it, so you never pick a folder per session.
 */
export function SettingsView({
  theme,
  setTheme,
}: {
  theme: "light" | "dark";
  setTheme: (t: "light" | "dark") => void;
}) {
  const [repos, setRepos] = useState<Repo[]>([]);
  const [repoErr, setRepoErr] = useState<string | null>(null);
  const [recipes, setRecipes] = useState("");
  const [worktreeRoot, setWorktreeRoot] = useState("");
  const [updMsg, setUpdMsg] = useState<string | null>(null);
  const [updBusy, setUpdBusy] = useState(false);
  const [editor, setEditor] = useState("code");
  const [autoResume, setAutoResume] = useState(true);
  const [mcpEnabled, setMcpEnabled] = useState(true);
  const [mcpPort, setMcpPort] = useState(4319);
  const [saved, setSaved] = useState<string | null>(null);
  const [claude, setClaude] = useState<ClaudeStatus | null>(null);

  // GitLab connection (used by the gitlab_mr gate).
  const [gl, setGl] = useState<GitlabStatus | null>(null);
  const [glHost, setGlHost] = useState("https://gitlab.com");
  const [glToken, setGlToken] = useState("");
  const [glMsg, setGlMsg] = useState<string | null>(null);

  function loadGl() {
    api.gitlabStatus().then((s) => {
      setGl(s);
      if (s.host) setGlHost(s.host);
    });
  }

  function loadRepos() {
    api.listRepos().then(setRepos).catch((e) => setRepoErr(String(e)));
  }

  useEffect(() => {
    loadRepos();
    api.getSetting("recipes_dir").then((v) => v && setRecipes(v));
    api.getSetting("worktree_root").then((v) => v && setWorktreeRoot(v));
    api.getSetting("editor_cmd").then((v) => v && setEditor(v));
    api.getSetting("auto_resume").then((v) => setAutoResume(v !== "false"));
    api.getSetting("mcp_enabled").then((v) => setMcpEnabled(v !== "false"));
    api.getSetting("mcp_port").then((v) => v && setMcpPort(Number(v) || 4319));
    if (!recipes) api.defaultRecipesDir().then((d) => setRecipes((r) => r || d)).catch(() => {});
    api.checkClaude().then(setClaude).catch(() => {});
    loadGl();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function saveToken() {
    try {
      await api.setGitlabToken(glHost, glToken);
      setGlToken("");
      setGlMsg("Token saved.");
      loadGl();
    } catch (e) {
      setGlMsg(String(e));
    }
  }

  async function addRepo() {
    setRepoErr(null);
    const p = await open({ directory: true, multiple: false, title: "Add a local git repository" });
    if (typeof p !== "string") return;
    try {
      const r = await api.addRepo(p);
      localStorage.setItem("lh_checkout", r.path); // last-used hint for the template dir
      loadRepos();
    } catch (e) {
      setRepoErr(String(e));
    }
  }

  async function save() {
    await api.setSetting("recipes_dir", recipes.trim());
    await api.setSetting("worktree_root", worktreeRoot.trim());
    await api.setSetting("editor_cmd", editor.trim() || "code");
    await api.setSetting("auto_resume", autoResume ? "true" : "false");
    await api.setSetting("mcp_enabled", mcpEnabled ? "true" : "false");
    await api.setSetting("mcp_port", String(mcpPort));
    localStorage.setItem("lh_recipes_dir", recipes.trim());
    setSaved("Saved.");
    setTimeout(() => setSaved(null), 2000);
  }

  return (
    <div className="main" style={{ maxWidth: 680 }}>
      <h1>Settings</h1>

      <h3>Appearance</h3>
      <div className="qs-modes">
        <button className={`qs-mode ${theme === "light" ? "on" : ""}`} onClick={() => setTheme("light")}>Light</button>
        <button className={`qs-mode ${theme === "dark" ? "on" : ""}`} onClick={() => setTheme("dark")}>Dark</button>
      </div>

      <h3>Repositories</h3>
      <p className="muted">
        Register the local git checkouts you work in. Every session runs in an isolated
        <strong> worktree</strong> cut from its repo; loops, knowledge and experts are scoped
        per repo. You pick which repo a session runs against when you start it.
      </p>
      <div className="list" style={{ maxWidth: 640, gap: 6, marginBottom: 10 }}>
        {repos.map((r) => (
          <div key={r.id} className="row" style={{ gap: 8, alignItems: "center" }}>
            <input
              className="reponame"
              value={r.label}
              onChange={(e) => setRepos((rs) => rs.map((x) => (x.id === r.id ? { ...x, label: e.target.value } : x)))}
              onBlur={(e) => api.renameRepo(r.id, e.target.value).then(loadRepos).catch((err) => setRepoErr(String(err)))}
            />
            <span className="grow mono" style={{ fontSize: 11, color: "var(--text-muted)", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{r.path}</span>
            <button className="iconbtn" title="remove repository" aria-label="remove repository" onClick={() => api.removeRepo(r.id).then(loadRepos).catch((err) => setRepoErr(String(err)))}>✕</button>
          </div>
        ))}
        {repos.length === 0 && <div className="muted" style={{ fontSize: 13 }}>No repositories yet.</div>}
      </div>
      <button onClick={addRepo}>+ Add repository…</button>
      {repoErr && <p className="err" style={{ marginTop: 8 }}>{repoErr}</p>}

      <h3>Recipes folder</h3>
      <p className="muted">Where loop recipe YAML files live (for a third-party agent to edit).</p>
      <input className="mono" style={{ width: "100%", maxWidth: 620 }} value={recipes} onChange={(e) => setRecipes(e.target.value)} />

      <h3>Worktree folder</h3>
      <p className="muted">
        Where per-session git worktrees are created. Leave blank for the default
        (<code>&lt;app-data&gt;/worktrees</code>); point it at a fast local disk for large repos.
      </p>
      <input className="mono" style={{ width: "100%", maxWidth: 620 }} value={worktreeRoot} placeholder="(default)" onChange={(e) => setWorktreeRoot(e.target.value)} />

      <h3>Editor command</h3>
      <p className="muted">Used by “Open in editor” on a session's worktree (e.g. <code>code</code>, <code>cursor</code>, <code>subl</code>).</p>
      <input className="mono" style={{ width: 200 }} value={editor} onChange={(e) => setEditor(e.target.value)} />

      <h3>Updates</h3>
      <p className="muted">loop-harness checks on launch. Check now (install from the banner that appears):</p>
      <div className="row">
        <button
          disabled={updBusy}
          onClick={async () => {
            setUpdBusy(true);
            setUpdMsg("Checking…");
            try {
              const u = await api.checkUpdate();
              setUpdMsg(
                u
                  ? `Update available: v${u.version} (you have v${u.current}). Restart or relaunch to get the install banner.`
                  : "You're on the latest version."
              );
            } catch (e) {
              setUpdMsg(String(e));
            } finally {
              setUpdBusy(false);
            }
          }}
        >
          Check for updates
        </button>
        {updMsg && <span className="muted">{updMsg}</span>}
      </div>

      <h3>Crash recovery</h3>
      <p className="muted">
        When the app restarts, pick up any runs that were mid-flight and resume them from
        where they stopped (fine-grained — continues the loop & agent thread).
      </p>
      <label className="inline">
        <input type="checkbox" checked={autoResume} onChange={(e) => setAutoResume(e.target.checked)} />
        Auto-resume interrupted sessions on launch
      </label>

      <div className="toolbar" style={{ marginTop: 18 }}>
        <button className="btn primary" onClick={save}>Save settings</button>
        {saved && <span className="ok">{saved}</span>}
      </div>

      <h3>Control from Claude Code (MCP)</h3>
      <p className="muted">
        Expose a localhost MCP server so Claude Code can drive this app — create/improve loops,
        start sessions, and check progress. Add it to Claude Code with:
      </p>
      <pre className="snapshot" style={{ userSelect: "all" }}>
        claude mcp add --transport http loop-harness http://127.0.0.1:{mcpPort}/mcp
      </pre>
      <div className="row">
        <label className="inline">
          <input type="checkbox" checked={mcpEnabled} onChange={(e) => setMcpEnabled(e.target.checked)} />
          Enable MCP server
        </label>
        <label className="inline">
          port
          <input type="number" style={{ width: 80 }} value={mcpPort} onChange={(e) => setMcpPort(Number(e.target.value) || 4319)} />
        </label>
      </div>
      <p className="muted">Bound to 127.0.0.1 only. Changes to enable/port apply on app restart.</p>

      <h3>GitLab</h3>
      <p className="muted">
        Connect a project access token to use the <code>gitlab_mr</code> gate (watch an MR's
        pipeline + threads). Stored in your OS keychain, never in the app DB.
        {gl?.configured ? " — currently connected." : ""}
      </p>
      <div className="row" style={{ maxWidth: 620 }}>
        <input className="mono" style={{ width: 240 }} value={glHost} onChange={(e) => setGlHost(e.target.value)} placeholder="https://gitlab.com" />
        <input
          type="password"
          className="grow"
          value={glToken}
          placeholder={gl?.configured ? "•••••• (stored)" : "glpat-…"}
          onChange={(e) => setGlToken(e.target.value)}
        />
      </div>
      <div className="row" style={{ marginTop: 6 }}>
        <button onClick={saveToken} disabled={!glToken}>Save token</button>
        <button onClick={() => api.testGitlab().then((u) => setGlMsg(`Connected as ${u}`)).catch((e) => setGlMsg(String(e)))}>Test</button>
        <button onClick={() => api.clearGitlabToken().then(() => { setGlMsg("Cleared."); loadGl(); })}>Clear</button>
        {glMsg && <span className="ok">{glMsg}</span>}
      </div>

      <h3>Agent</h3>
      <p className="muted">
        {claude == null
          ? "Checking claude…"
          : claude.installed
            ? `claude ${claude.version ?? ""} — runs on your subscription (no API key).`
            : "claude CLI not found. Install it and run `claude login`."}
      </p>
      <p className="muted">
        Issue reading and GitLab actions use whatever MCP servers your <code>claude</code> is
        configured with (the app spawns your CLI, inheriting its config).
      </p>
    </div>
  );
}
