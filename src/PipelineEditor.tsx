import { useState } from "react";
import type {
  AgentRole,
  GateSource,
  PipelineDefinition,
  Step,
  StepKind,
  SuccessCriteria,
} from "./types";
import { newRole, newStep } from "./types";

type Patch<T> = (next: T) => void;

export function PipelineEditor({
  definition,
  onChange,
}: {
  definition: PipelineDefinition;
  onChange: Patch<PipelineDefinition>;
}) {
  const [jsonMode, setJsonMode] = useState(false);
  const [jsonText, setJsonText] = useState("");
  const [jsonError, setJsonError] = useState<string | null>(null);

  function enterJson() {
    setJsonText(JSON.stringify(definition, null, 2));
    setJsonError(null);
    setJsonMode(true);
  }
  function applyJson() {
    try {
      const parsed = JSON.parse(jsonText) as PipelineDefinition;
      onChange(parsed);
      setJsonError(null);
      setJsonMode(false);
    } catch (e) {
      setJsonError(String(e));
    }
  }

  const set = (patch: Partial<PipelineDefinition>) => onChange({ ...definition, ...patch });

  if (jsonMode) {
    return (
      <div className="editor">
        <div className="toolbar">
          <strong>Raw JSON</strong>
          <span className="spacer" />
          <button onClick={applyJson}>Apply</button>
          <button onClick={() => setJsonMode(false)}>Cancel</button>
        </div>
        {jsonError && <p className="err">{jsonError}</p>}
        <textarea
          className="json"
          value={jsonText}
          spellCheck={false}
          onChange={(e) => setJsonText(e.target.value)}
        />
      </div>
    );
  }

  return (
    <div className="editor">
      <div className="toolbar">
        <strong>Editor</strong>
        <span className="spacer" />
        <button onClick={enterJson}>Edit as JSON</button>
      </div>

      <label className="field">
        <span>Name</span>
        <input value={definition.name} onChange={(e) => set({ name: e.target.value })} />
      </label>
      <label className="field">
        <span>Working dir</span>
        <input
          value={definition.working_dir ?? ""}
          placeholder="(project directory)"
          onChange={(e) => set({ working_dir: e.target.value || null })}
        />
      </label>
      <label className="field">
        <span>Default model</span>
        <input
          value={definition.default_model ?? ""}
          placeholder="e.g. opus / sonnet (optional)"
          onChange={(e) => set({ default_model: e.target.value || null })}
        />
      </label>

      <RolesEditor
        roles={definition.roles}
        onChange={(roles) => set({ roles })}
      />

      <h3>Steps</h3>
      <StepList
        steps={definition.steps}
        roles={definition.roles}
        onChange={(steps) => set({ steps })}
      />
    </div>
  );
}

function RolesEditor({ roles, onChange }: { roles: AgentRole[]; onChange: Patch<AgentRole[]> }) {
  const update = (i: number, patch: Partial<AgentRole>) =>
    onChange(roles.map((r, idx) => (idx === i ? { ...r, ...patch } : r)));
  return (
    <section className="roles">
      <h3>
        Agent roles (experts)
        <button className="add" onClick={() => onChange([...roles, newRole()])}>+ role</button>
      </h3>
      {roles.length === 0 && <p className="muted">No roles yet. Add one to use agent steps.</p>}
      {roles.map((r, i) => (
        <div className="card" key={r.id}>
          <div className="row">
            <input
              className="grow"
              value={r.name}
              placeholder="role name"
              onChange={(e) => update(i, { name: e.target.value })}
            />
            <code className="rid">{r.id}</code>
            <button onClick={() => onChange(roles.filter((_, idx) => idx !== i))}>✕</button>
          </div>
          <div className="row">
            <input
              className="grow"
              value={r.model ?? ""}
              placeholder="model (optional)"
              onChange={(e) => update(i, { model: e.target.value || null })}
            />
            <input
              value={r.effort ?? ""}
              placeholder="effort"
              onChange={(e) => update(i, { effort: e.target.value || null })}
            />
            <select
              value={r.permission_mode}
              onChange={(e) => update(i, { permission_mode: e.target.value as AgentRole["permission_mode"] })}
            >
              <option value="default">default</option>
              <option value="acceptEdits">acceptEdits</option>
              <option value="plan">plan</option>
              <option value="bypassPermissions">bypassPermissions (danger)</option>
            </select>
          </div>
          <textarea
            value={r.system_prompt ?? ""}
            placeholder="system prompt (optional)"
            onChange={(e) => update(i, { system_prompt: e.target.value || null })}
          />
        </div>
      ))}
    </section>
  );
}

function StepList({
  steps,
  roles,
  onChange,
}: {
  steps: Step[];
  roles: AgentRole[];
  onChange: Patch<Step[]>;
}) {
  const update = (i: number, next: Step) =>
    onChange(steps.map((s, idx) => (idx === i ? next : s)));
  const move = (i: number, dir: -1 | 1) => {
    const j = i + dir;
    if (j < 0 || j >= steps.length) return;
    const copy = steps.slice();
    [copy[i], copy[j]] = [copy[j], copy[i]];
    onChange(copy);
  };
  const add = (type: StepKind["type"]) =>
    onChange([...steps, newStep(type, roles[0]?.id)]);

  return (
    <div className="steplist">
      {steps.map((s, i) => (
        <StepRow
          key={s.id}
          step={s}
          roles={roles}
          onChange={(next) => update(i, next)}
          onMoveUp={() => move(i, -1)}
          onMoveDown={() => move(i, 1)}
          onRemove={() => onChange(steps.filter((_, idx) => idx !== i))}
        />
      ))}
      <div className="addbar">
        <button onClick={() => add("command")}>+ command</button>
        <button onClick={() => add("agent")}>+ agent</button>
        <button onClick={() => add("gate")}>+ gate</button>
        <button onClick={() => add("loop")}>+ loop</button>
        <button onClick={() => add("parallel")}>+ parallel</button>
      </div>
    </div>
  );
}

function StepRow({
  step,
  roles,
  onChange,
  onMoveUp,
  onMoveDown,
  onRemove,
}: {
  step: Step;
  roles: AgentRole[];
  onChange: Patch<Step>;
  onMoveUp: () => void;
  onMoveDown: () => void;
  onRemove: () => void;
}) {
  const setKind = (kind: StepKind) => onChange({ ...step, kind });
  return (
    <div className={`card step step-${step.kind.type}`}>
      <div className="row">
        <span className="badge">{step.kind.type}</span>
        <input
          className="grow"
          value={step.name}
          onChange={(e) => onChange({ ...step, name: e.target.value })}
        />
        <button onClick={onMoveUp} title="move up">↑</button>
        <button onClick={onMoveDown} title="move down">↓</button>
        <button onClick={onRemove} title="remove">✕</button>
      </div>
      <KindFields kind={step.kind} roles={roles} onChange={setKind} />
    </div>
  );
}

function KindFields({
  kind,
  roles,
  onChange,
}: {
  kind: StepKind;
  roles: AgentRole[];
  onChange: Patch<StepKind>;
}) {
  switch (kind.type) {
    case "command":
      return (
        <CommandFields
          command={kind.command}
          shell={kind.shell}
          success={kind.success}
          onChange={(p) => onChange({ ...kind, ...p })}
        />
      );
    case "agent":
      return (
        <>
          <div className="row">
            <select
              value={kind.role_id}
              onChange={(e) => onChange({ ...kind, role_id: e.target.value })}
            >
              <option value="">(select role)</option>
              {roles.map((r) => (
                <option key={r.id} value={r.id}>{r.name}</option>
              ))}
            </select>
          </div>
          <textarea
            value={kind.prompt}
            placeholder="prompt (supports {{gate_output}} in loops)"
            onChange={(e) => onChange({ ...kind, prompt: e.target.value })}
          />
        </>
      );
    case "gate": {
      const src = kind.source;
      const setSource = (source: GateSource["source"]) => {
        if (source === src.source) return;
        onChange({
          ...kind,
          source:
            source === "gitlab_mr"
              ? { source: "gitlab_mr", project: "", mr_iid: "{{mr_iid}}", poll_secs: 15, timeout_secs: 1800, require_threads_resolved: true }
              : { source: "command", command: "", shell: "auto", cwd: null, env: {}, success: { match: "exit_zero" } },
        });
      };
      return (
        <>
          <div className="row">
            <label className="inline">
              gate source
              <select value={src.source} onChange={(e) => setSource(e.target.value as GateSource["source"])}>
                <option value="command">command</option>
                <option value="gitlab_mr">GitLab MR</option>
              </select>
            </label>
          </div>
          {src.source === "command" ? (
            <CommandFields
              command={src.command}
              shell={src.shell}
              success={src.success}
              onChange={(p) => onChange({ ...kind, source: { ...src, ...p } })}
            />
          ) : (
            <div className="loopbody">
              <input
                value={src.project}
                placeholder="project (group/repo or {{project}})"
                onChange={(e) => onChange({ ...kind, source: { ...src, project: e.target.value } })}
              />
              <input
                value={src.mr_iid}
                placeholder="MR iid (e.g. 42 or {{mr_iid}})"
                onChange={(e) => onChange({ ...kind, source: { ...src, mr_iid: e.target.value } })}
              />
              <div className="row">
                <label className="inline">
                  poll s
                  <input type="number" min={5} value={src.poll_secs}
                    onChange={(e) => onChange({ ...kind, source: { ...src, poll_secs: Number(e.target.value) } })} />
                </label>
                <label className="inline">
                  timeout s
                  <input type="number" min={0} value={src.timeout_secs}
                    onChange={(e) => onChange({ ...kind, source: { ...src, timeout_secs: Number(e.target.value) } })} />
                </label>
                <label className="inline">
                  <input type="checkbox" checked={src.require_threads_resolved}
                    onChange={(e) => onChange({ ...kind, source: { ...src, require_threads_resolved: e.target.checked } })} />
                  threads resolved
                </label>
              </div>
            </div>
          )}
        </>
      );
    }
    case "loop":
      return (
        <div className="loopbody">
          <div className="row">
            <label className="inline">
              max iters
              <input
                type="number"
                min={1}
                value={kind.termination.max_iterations ?? ""}
                onChange={(e) =>
                  onChange({
                    ...kind,
                    termination: {
                      ...kind.termination,
                      max_iterations: e.target.value ? Number(e.target.value) : null,
                    },
                  })
                }
              />
            </label>
            <label className="inline grow">
              gate step
              <select
                value={kind.gate_step_id ?? ""}
                onChange={(e) => onChange({ ...kind, gate_step_id: e.target.value || null })}
              >
                <option value="">(none)</option>
                {kind.steps.map((s) => (
                  <option key={s.id} value={s.id}>{s.name}</option>
                ))}
              </select>
            </label>
          </div>
          <textarea
            value={kind.feedback_prompt ?? ""}
            placeholder="feedback prompt for retries (optional)"
            onChange={(e) => onChange({ ...kind, feedback_prompt: e.target.value || null })}
          />
          <div className="nested">
            <StepList
              steps={kind.steps}
              roles={roles}
              onChange={(steps) => onChange({ ...kind, steps })}
            />
          </div>
        </div>
      );
    case "parallel":
      return (
        <div className="loopbody">
          <p className="muted">
            Children run concurrently (all must pass). For agents that edit the same
            files, use worktree isolation to avoid collisions.
          </p>
          <div className="nested">
            <StepList
              steps={kind.steps}
              roles={roles}
              onChange={(steps) => onChange({ ...kind, steps })}
            />
          </div>
        </div>
      );
  }
}

function CommandFields({
  command,
  shell,
  success,
  onChange,
}: {
  command: string;
  shell: string;
  success: SuccessCriteria;
  onChange: (p: { command?: string; shell?: any; success?: SuccessCriteria }) => void;
}) {
  return (
    <>
      <div className="row">
        <input
          className="grow mono"
          value={command}
          placeholder="shell command, e.g. npm test"
          onChange={(e) => onChange({ command: e.target.value })}
        />
        <select value={shell} onChange={(e) => onChange({ shell: e.target.value })}>
          <option value="auto">auto</option>
          <option value="sh">sh</option>
          <option value="bash">bash</option>
          <option value="cmd">cmd</option>
          <option value="power_shell">powershell</option>
        </select>
      </div>
      <div className="row">
        <label className="inline">
          success
          <select
            value={success.match}
            onChange={(e) => {
              const m = e.target.value as SuccessCriteria["match"];
              if (m === "exit_zero") onChange({ success: { match: m } });
              else if (m === "exit_code") onChange({ success: { match: m, code: 0 } });
              else onChange({ success: { match: m, pattern: "" } });
            }}
          >
            <option value="exit_zero">exit 0</option>
            <option value="exit_code">exit code</option>
            <option value="stdout_matches">stdout matches</option>
            <option value="stdout_not_matches">stdout not matches</option>
          </select>
        </label>
        {success.match === "exit_code" && (
          <input
            type="number"
            value={success.code}
            onChange={(e) => onChange({ success: { match: "exit_code", code: Number(e.target.value) } })}
          />
        )}
        {(success.match === "stdout_matches" || success.match === "stdout_not_matches") && (
          <input
            className="grow mono"
            value={success.pattern}
            placeholder="regex"
            onChange={(e) => onChange({ success: { match: success.match, pattern: e.target.value } })}
          />
        )}
      </div>
    </>
  );
}
