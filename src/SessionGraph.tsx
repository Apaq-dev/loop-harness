import { useEffect, useMemo } from "react";
import {
  ReactFlow,
  Background,
  Panel,
  MarkerType,
  useReactFlow,
  useNodesState,
  useEdgesState,
  type Node,
  type Edge,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { Icon } from "./icons";
import type { PipelineDefinition, Step } from "./types";

/** Zoom/fit controls as a plain themed panel (xyflow's own Controls render blank
 * against our theme). Must be inside <ReactFlow> to use useReactFlow. */
function GraphControls() {
  const rf = useReactFlow();
  return (
    <Panel position="bottom-left" className="gctl">
      <button className="gctl-btn" title="Zoom in" onClick={() => rf.zoomIn()}><Icon name="plus" size={15} /></button>
      <button className="gctl-btn" title="Zoom out" onClick={() => rf.zoomOut()}><Icon name="minus" size={15} /></button>
      <button className="gctl-btn" title="Fit / reset" onClick={() => rf.fitView()}><Icon name="fit" size={15} /></button>
    </Panel>
  );
}
import type { StepRunRecord } from "./api";

type StatusMap = Map<string, { status: string; iter: number }>;

const COLORS: Record<string, { bg: string; border: string }> = {
  passed: { bg: "var(--ok-bg)", border: "var(--ok)" },
  completed: { bg: "var(--ok-bg)", border: "var(--ok)" },
  failed: { bg: "var(--fail-bg)", border: "var(--fail)" },
  running: { bg: "var(--warn-bg)", border: "var(--warn)" },
  skipped: { bg: "var(--neutral-bg)", border: "var(--border-strong)" },
  pending: { bg: "var(--card)", border: "var(--border-strong)" },
};

function label(step: Step, info?: { iter: number }): string {
  const k = step.kind.type;
  const icon =
    k === "loop" ? "⟳" : k === "parallel" ? "⇉" : k === "wait" ? "⏸" : k === "gate" ? "✓" : k === "agent" ? "✦" : "›";
  const iter = info && info.iter > 0 ? `  ·  iter ${info.iter}` : "";
  return `${icon}  ${step.name}${iter}`;
}

/** All step ids, depth-first through loop/parallel children — a cheap structure
 *  signature so the graph only rebuilds when the recipe shape changes. (#8) */
function stepIds(steps: Step[]): string[] {
  const out: string[] = [];
  for (const s of steps) {
    out.push(s.id);
    if (s.kind.type === "loop" || s.kind.type === "parallel") {
      out.push(...stepIds((s.kind as { steps: Step[] }).steps));
    }
  }
  return out;
}

/** Flatten the (possibly nested) steps into positioned nodes + arrows. */
function build(steps: Step[], byId: StatusMap): { nodes: Node[]; edges: Edge[] } {
  const nodes: Node[] = [];
  const edges: Edge[] = [];
  const row = { y: 0 };

  const arrow = (source: string, target: string, dashed = false, text?: string): Edge => ({
    id: `${source}->${target}${dashed ? "-r" : ""}`,
    source,
    target,
    label: text,
    animated: dashed,
    markerEnd: { type: MarkerType.ArrowClosed, width: 16, height: 16 },
    style: dashed ? { stroke: "var(--warn)", strokeDasharray: "5 4" } : { stroke: "var(--border-strong)" },
  });

  function walk(list: Step[], depth: number, parentPrev: string | null): string | null {
    let prev = parentPrev;
    for (const step of list) {
      const info = byId.get(step.id);
      const status = info?.status ?? "pending";
      const c = COLORS[status] ?? COLORS.pending;
      nodes.push({
        id: step.id,
        position: { x: depth * 280 + 20, y: row.y * 86 + 10 },
        data: { label: label(step, info) },
        draggable: true,
        className: status === "running" ? "rf-running" : undefined,
        style: {
          background: c.bg,
          border: `2px solid ${c.border}`,
          borderRadius: 10,
          padding: "8px 12px",
          fontSize: 13,
          fontWeight: 600,
          width: 220,
          color: "var(--text)",
        },
      });
      row.y += 1;
      if (prev) edges.push(arrow(prev, step.id));

      const kind = step.kind.type;
      if (kind === "loop" || kind === "parallel") {
        const children = (step.kind as { steps: Step[] }).steps;
        const firstChild = children[0]?.id;
        if (firstChild) edges.push(arrow(step.id, firstChild));
        const lastChild = walk(children, depth + 1, null);
        // loop-back "retry" edge so the cycle reads like a loop
        if (kind === "loop" && lastChild && firstChild && lastChild !== firstChild) {
          edges.push(arrow(lastChild, firstChild, true, "retry"));
        }
      }
      prev = step.id; // top-level flow continues from the container/step itself
    }
    return prev;
  }

  walk(steps, 0, null);
  return { nodes, edges };
}

export function SessionGraph({
  snapshot,
  runs,
  onSelect,
}: {
  snapshot: PipelineDefinition;
  runs: StepRunRecord[];
  onSelect?: (stepId: string) => void;
}) {
  // (#8 perf) The session detail reloads on every step/status/chat event, handing
  // us fresh `snapshot`/`runs` object refs each time — which rebuilt the whole
  // graph and reset every node. Key the rebuild on cheap *content* signatures so
  // identical reloads are no-ops (and dragged positions survive).
  const structSig = useMemo(() => stepIds(snapshot.steps).join("|"), [snapshot]);
  const statusSig = runs
    .map((r) => `${r.step_id ?? r.name}:${r.status}:${r.iteration}`)
    .join("|");
  const built = useMemo(() => {
    // Key by the snapshot step id (not name, which repeats across phases). Fall
    // back to name only for pre-#34 runs with no step_id. (#34)
    const byId: StatusMap = new Map();
    for (const r of runs) {
      const key = r.step_id ?? r.name;
      const prev = byId.get(key);
      if (!prev || r.iteration >= prev.iter) byId.set(key, { status: r.status, iter: r.iteration });
    }
    return build(snapshot.steps, byId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [structSig, statusSig]);

  const [nodes, setNodes, onNodesChange] = useNodesState(built.nodes);
  const [edges, setEdges, onEdgesChange] = useEdgesState(built.edges);

  // Live-update status/colors while preserving any dragged positions.
  useEffect(() => {
    setNodes((cur) =>
      built.nodes.map((bn) => {
        const existing = cur.find((c) => c.id === bn.id);
        return existing ? { ...bn, position: existing.position } : bn;
      })
    );
    setEdges(built.edges);
  }, [built, setNodes, setEdges]);

  if (snapshot.steps.length === 0) return <p className="muted">No steps.</p>;

  return (
    <div className="rfwrap">
      <ReactFlow
        nodes={nodes}
        edges={edges}
        onNodesChange={onNodesChange}
        onEdgesChange={onEdgesChange}
        onNodeClick={(_, n) => onSelect?.(n.id)}
        nodesConnectable={false}
        fitView
        proOptions={{ hideAttribution: true }}
      >
        <Background gap={16} />
        <GraphControls />
      </ReactFlow>
    </div>
  );
}
