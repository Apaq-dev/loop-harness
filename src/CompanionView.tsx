import { useEffect, useState } from "react";
import { api, type Companion, type PixelArt } from "./api";

const PRIMARIES: { key: "throughput" | "precision" | "insight" | "resilience"; label: string; blurb: string }[] = [
  { key: "throughput", label: "Throughput", blurb: "compute · uptime" },
  { key: "precision", label: "Precision", blurb: "clock · crit · evasion" },
  { key: "insight", label: "Insight", blurb: "bandwidth · memory" },
  { key: "resilience", label: "Resilience", blurb: "uptime · hardening" },
];

function cost(v: number) {
  return 20 + v * 6;
}

function PixelSprite({ art, scale = 9 }: { art: PixelArt; scale?: number }) {
  const rects: React.ReactNode[] = [];
  for (let y = 0; y < art.h; y++)
    for (let x = 0; x < art.w; x++) {
      const idx = art.rows[y][x];
      if (idx === 0) continue;
      rects.push(<rect key={`${x}-${y}`} x={x} y={y} width={1.02} height={1.02} fill={art.palette[idx]} />);
    }
  return (
    <svg className="pixelsprite" width={art.w * scale} height={art.h * scale} viewBox={`0 0 ${art.w} ${art.h}`} shapeRendering="crispEdges">
      {rects}
    </svg>
  );
}

export function CompanionView() {
  const [c, setC] = useState<Companion | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState("");

  async function refresh() {
    setC(await api.companionGet());
  }
  useEffect(() => {
    refresh().catch((e) => setMsg(String(e)));
    const iv = setInterval(() => api.companionGet().then(setC).catch(() => {}), 5000);
    return () => clearInterval(iv);
  }, []);

  async function train(stat: string) {
    try {
      setC(await api.trainStat(stat));
      setMsg(null);
    } catch (e) {
      setMsg(String(e));
    }
  }
  async function saveName() {
    await api.renameCompanion(name);
    setEditing(false);
    refresh();
  }

  if (!c) return <div className="placeholder">Hatching…</div>;
  const val = (k: string) => (c as unknown as Record<string, number>)[k];
  const d = c.derived;

  return (
    <div className="compwrap">
      <div className="comptop">
        <span className="cores">◆ {c.cycles} Cycles</span>
        <span className="spacer" />
        <span className="muted">Power {d.power_rating} · {c.stage} · Lv {c.level}</span>
      </div>
      {msg && <p className="err" style={{ padding: "0 4px" }}>{msg}</p>}

      <div className="csheet">
        <div className="comp-stage" style={{ ["--hue" as string]: c.accent }}>
          <PixelSprite art={c.pixels} scale={Math.max(5, Math.round(210 / c.pixels.w))} />
          {editing ? (
            <div className="row" style={{ justifyContent: "center" }}>
              <input value={name} autoFocus onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && saveName()} />
              <button onClick={saveName}>ok</button>
            </div>
          ) : (
            <div className="comp-name" onClick={() => { setName(c.name); setEditing(true); }} title="rename">
              {c.name} ✎
            </div>
          )}
          <div className="comp-mood">
            {c.revealed ? `${c.archetype} · ${c.stage}` : `${c.stage} — ${c.archetype} to evolve`}
          </div>
        </div>

        <div className="csheet-right">
          <h3>Stats</h3>
          <div className="primaries">
            {PRIMARIES.map((p) => {
              const v = val(p.key);
              const cst = cost(v);
              return (
                <div className="prow" key={p.key}>
                  <div className="pstat">
                    <span className="pval">{v}</span>
                    <span className="plabel">{p.label}</span>
                    <span className="muted pblurb">{p.blurb}</span>
                  </div>
                  <button onClick={() => train(p.key)} disabled={c.cycles < cst}>train · {cst}◆</button>
                </div>
              );
            })}
          </div>

          <h3>Derived</h3>
          <div className="derived">
            <D label="Uptime" v={d.uptime} />
            <D label="Compute" v={d.compute} />
            <D label="Bandwidth" v={d.bandwidth} />
            <D label="Clock" v={d.clock} />
            <D label="Crit %" v={Math.round(d.crit * 10) / 10} />
            <D label="Evasion" v={d.evasion} />
            <D label="Hardening" v={d.hardening} />
            <D label="Memory" v={d.memory} />
          </div>

          <p className="muted comp-hint">
            Cycles come from shipping (issues, green gates, knowledge). Spend them to train your
            construct; it hatches into its archetype at level 7, then evolves through Juvenile (11),
            Adult (15), Elite (20) and Apex (26) — each form more intricate than the last.
          </p>
        </div>
      </div>
    </div>
  );
}

function D({ label, v }: { label: string; v: number }) {
  return (
    <div className="dcell">
      <div className="dval">{v}</div>
      <div className="dlabel">{label}</div>
    </div>
  );
}
