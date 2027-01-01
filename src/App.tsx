import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { api, type ClaudeStatus } from "./api";
import { Icon, type IconName } from "./icons";
import { PipelinesView } from "./PipelinesView";
import { SessionsHome } from "./SessionsHome";
import { KpisView } from "./KpisView";
import { KnowledgeView } from "./KnowledgeView";
import { ExpertsView } from "./ExpertsView";
import { CompanionView } from "./CompanionView";
import { SettingsView } from "./SettingsView";
import "./App.css";

interface DbHealth {
  schema_version: number;
  pipelines: number;
  sessions: number;
}

type View = "sessions" | "pipelines" | "insights" | "experts" | "knowledge" | "companion" | "settings";

// Primary (the core loop of work) and secondary (supporting tools) are grouped
// in the rail so the essentials don't compete with the extras.
const PRIMARY: { key: View; label: string; icon: IconName; hint: string }[] = [
  { key: "sessions", label: "Sessions", icon: "activity", hint: "Your runs & chats" },
  { key: "pipelines", label: "Loops", icon: "loop", hint: "Recipes you can run" },
];
const SECONDARY: { key: View; label: string; icon: IconName; hint: string }[] = [
  { key: "insights", label: "Insights", icon: "grid", hint: "Spend & throughput KPIs" },
  { key: "experts", label: "Experts", icon: "user", hint: "Reusable agent personas" },
  { key: "knowledge", label: "Knowledge", icon: "book", hint: "Project memory" },
  // "companion" is intentionally not listed — it's an easter egg (Konami code).
];

function App() {
  const [view, setView] = useState<View>("sessions");
  const [health, setHealth] = useState<DbHealth | null>(null);
  const [claude, setClaude] = useState<ClaudeStatus | null>(null);
  const [repo, setRepo] = useState<string | null>(null);
  const [counts, setCounts] = useState<{ waiting: number; running: number }>({ waiting: 0, running: 0 });
  const [update, setUpdate] = useState<import("./api").UpdateInfo | null>(null);
  const [updating, setUpdating] = useState(false);
  const [updateErr, setUpdateErr] = useState<string | null>(null);
  const [theme, setTheme] = useState<"light" | "dark">(
    () => (localStorage.getItem("theme") as "light" | "dark") || "light"
  );

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    localStorage.setItem("theme", theme);
  }, [theme]);

  const loadHealth = useCallback(() => {
    invoke<DbHealth>("db_health").then(setHealth).catch(() => {});
  }, []);

  // Refetch health + the configured repo whenever the view changes, so editing
  // Settings is reflected immediately in the topbar.
  useEffect(() => {
    loadHealth();
    api.getSetting("repo_path").then((v) => setRepo(v && v.trim() ? v.trim() : null)).catch(() => {});
  }, [loadHealth, view]);

  // One update check on launch (non-blocking). Manual re-check lives in Settings.
  useEffect(() => {
    api.checkUpdate().then(setUpdate).catch(() => {});
  }, []);

  useEffect(() => {
    api.checkClaude().then(setClaude).catch(() => {});
  }, []);

  // Easter egg: the Konami code (↑↑↓↓←→←→ B A) reveals the hidden Companion.
  useEffect(() => {
    const seq = [
      "arrowup", "arrowup", "arrowdown", "arrowdown",
      "arrowleft", "arrowright", "arrowleft", "arrowright", "b", "a",
    ];
    let pos = 0;
    const onKey = (e: KeyboardEvent) => {
      const k = e.key.toLowerCase();
      pos = k === seq[pos] ? pos + 1 : k === seq[0] ? 1 : 0;
      if (pos === seq.length) {
        pos = 0;
        setView("companion");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Cross-view navigation (e.g. the empty Sessions state routing to Loops). (UX-M1)
  useEffect(() => {
    const h = (e: Event) => {
      const v = (e as CustomEvent<View>).detail;
      if (v) setView(v);
    };
    window.addEventListener("lh:navigate", h as EventListener);
    return () => window.removeEventListener("lh:navigate", h as EventListener);
  }, []);

  // Live waiting/active counts so the Sessions rail item flags checkpoints from
  // any view.
  const refreshCounts = useCallback(() => {
    api
      .listSessions()
      .then((ls) =>
        setCounts({
          waiting: ls.filter((s) => s.status === "waiting").length,
          running: ls.filter((s) => s.status === "running").length,
        })
      )
      .catch(() => {});
  }, []);
  useEffect(() => {
    refreshCounts();
    const subs = [
      listen("run:status", refreshCounts),
      listen("run:step", refreshCounts),
      listen("chat:status", refreshCounts),
    ];
    const iv = setInterval(refreshCounts, 4000);
    return () => {
      subs.forEach((s) => s.then((f) => f()));
      clearInterval(iv);
    };
  }, [refreshCounts]);

  const title =
    [...PRIMARY, ...SECONDARY].find((n) => n.key === view)?.label ??
    (view === "settings" ? "Settings" : view === "companion" ? "Companion" : "");
  const needsSetup = !repo || claude?.installed === false;

  function startNew() {
    setView("sessions");
    window.dispatchEvent(new CustomEvent("lh:new-session"));
  }

  const railBtn = (n: { key: View; label: string; icon: IconName; hint: string }) => (
    <button
      key={n.key}
      className={`rail-btn ${view === n.key ? "on" : ""}`}
      onClick={() => setView(n.key)}
      title={n.hint}
    >
      <span className="rail-icon"><Icon name={n.icon} /></span>
      <span className="rail-label">{n.label}</span>
      {n.key === "sessions" && counts.waiting > 0 && (
        <span className="rail-badge wait" title={`${counts.waiting} waiting for you`}>{counts.waiting}</span>
      )}
      {n.key === "sessions" && counts.waiting === 0 && counts.running > 0 && (
        <span className="rail-badge run" title={`${counts.running} running`}>{counts.running}</span>
      )}
    </button>
  );

  return (
    <div className="app">
      <nav className="rail">
        <div className="rail-brand" title="Loop Harness">LH</div>
        {PRIMARY.map(railBtn)}
        <div className="rail-divider" />
        {SECONDARY.map(railBtn)}
        <div className="rail-divider" />
        <button
          className={`rail-btn ${view === "settings" ? "on" : ""}`}
          onClick={() => setView("settings")}
          title="Settings"
        >
          <span className="rail-icon"><Icon name="gear" /></span>
          <span className="rail-label">Settings</span>
        </button>
        <span className="rail-spacer" />
      </nav>

      <header className="topbar">
        <strong className="topbar-title">{title}</strong>
        <span className="spacer" />
        <button className="topbar-new" onClick={startNew}><Icon name="plus" size={15} /> New</button>
        <button
          className={`repochip ${repo ? "" : "bad"}`}
          title={repo ?? "No repo set — click to choose your repository"}
          onClick={() => setView("settings")}
        >
          <Icon name={repo ? "folder" : "alert"} size={13} />
          {repo ? repo.split("/").filter(Boolean).pop() : "Set repo"}
        </button>
        <span
          className={`claudestat ${claude?.installed ? "ok" : "bad"}`}
          title={claude?.installed ? claude.version ?? "" : "claude CLI not found — install & run `claude login`"}
        >
          {claude == null ? "claude: …" : claude.installed ? "claude ✓" : "claude ✗"}
        </span>
      </header>

      <div className="body">
        {update && (
          <div className="updatebanner">
            <Icon name="zap" size={15} />
            <strong>Update available — v{update.version}</strong>
            <span className="muted">(you have v{update.current})</span>
            {counts.running + counts.waiting > 0 && (
              <span className="muted">· a session is active; it will restart</span>
            )}
            {updateErr && <span className="err" style={{ fontSize: 11 }}>{updateErr}</span>}
            <span className="spacer" />
            <button
              className="btn primary"
              disabled={updating}
              onClick={async () => {
                setUpdating(true);
                setUpdateErr(null);
                try {
                  await api.installUpdate(); // app restarts on success
                } catch (e) {
                  setUpdating(false);
                  setUpdateErr(String(e));
                }
              }}
            >
              {updating ? "Installing…" : "Install & restart"}
            </button>
            <button className="iconbtn" title="dismiss" onClick={() => setUpdate(null)}>✕</button>
          </div>
        )}
        {needsSetup && (
          <div className="setupbanner">
            <Icon name="alert" size={15} />
            <strong>Finish setup:</strong>
            {!repo && <span className="setup-item">choose your local repo</span>}
            {claude?.installed === false && (
              <span className="setup-item">install the <code>claude</code> CLI &amp; run <code>claude login</code></span>
            )}
            <span className="spacer" />
            <button onClick={() => setView("settings")}>Open Settings →</button>
          </div>
        )}
        <div className="bodyview">
          {view === "sessions" ? (
            <SessionsHome />
          ) : view === "pipelines" ? (
            <PipelinesView onChanged={loadHealth} />
          ) : view === "insights" ? (
            <KpisView />
          ) : view === "experts" ? (
            <ExpertsView />
          ) : view === "companion" ? (
            <CompanionView />
          ) : view === "settings" ? (
            <SettingsView theme={theme} setTheme={setTheme} />
          ) : (
            <KnowledgeView />
          )}
        </div>
      </div>

      <footer className="statusbar">
        {health
          ? `DB v${health.schema_version} · ${health.pipelines} loops · ${health.sessions} sessions`
          : "DB: …"}
      </footer>
    </div>
  );
}

export default App;
