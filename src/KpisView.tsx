import { useEffect, useState } from "react";
import { api, type GlobalKpis } from "./api";

function fmtDur(secs: number): string {
  if (secs < 90) return `${Math.round(secs)}s`;
  const m = secs / 60;
  if (m < 90) return `${Math.round(m)}m`;
  return `${(m / 60).toFixed(1)}h`;
}

function Stat({ label, value, sub }: { label: string; value: string; sub?: string }) {
  return (
    <div className="kpi-card">
      <div className="kpi-label">{label}</div>
      <div className="kpi-value">{value}</div>
      {sub && <div className="kpi-sub muted">{sub}</div>}
    </div>
  );
}

export function KpisView() {
  const [k, setK] = useState<GlobalKpis | null>(null);
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    api.globalKpis().then(setK).catch((e) => setErr(String(e)));
  }, []);

  if (err) return <div className="kpis err">{err}</div>;
  if (!k) return <div className="kpis muted">Loading…</div>;

  const passRate = k.gate_pass_rate == null ? "—" : `${Math.round(k.gate_pass_rate * 100)}%`;
  const maxDay = Math.max(...k.spend_by_day.map((d) => d.cost_usd), 0) || 1;
  const slot = k.spend_by_day.length ? 620 / k.spend_by_day.length : 620;

  return (
    <div className="kpis">
      <h1 style={{ marginTop: 0 }}>Insights</h1>
      <div className="kpi-cards">
        <Stat label="Sessions" value={String(k.sessions)} sub={`${k.completed} done · ${k.failed} failed · ${k.running} live`} />
        <Stat label="Total spend" value={`$${k.cost_usd.toFixed(2)}`} sub={`${k.tokens.toLocaleString()} tokens`} />
        <Stat label="Gate pass rate" value={passRate} sub="of gate runs" />
        <Stat label="Avg duration" value={k.avg_duration_secs == null ? "—" : fmtDur(k.avg_duration_secs)} sub="per finished session" />
      </div>

      <h3>Spend · last {k.spend_by_day.length} day{k.spend_by_day.length !== 1 ? "s" : ""}</h3>
      {k.spend_by_day.length === 0 ? (
        <p className="muted">No spend recorded yet.</p>
      ) : (
        <svg viewBox="0 0 680 200" width="100%" className="chartsvg artframe" style={{ padding: 12 }}>
          <line className="chart-axis" x1={40} y1={170} x2={660} y2={170} />
          {k.spend_by_day.map((d, i) => {
            const x = 40 + slot * i;
            const h = (d.cost_usd / maxDay) * 140;
            return (
              <g key={d.day}>
                <rect className="chart-bar" x={x + slot * 0.15} y={170 - h} width={slot * 0.7} height={h} rx={3}>
                  <title>{`${d.day}: $${d.cost_usd.toFixed(2)}`}</title>
                </rect>
                <text className="chart-label" x={x + slot / 2} y={186} textAnchor="middle">{d.day.slice(5)}</text>
              </g>
            );
          })}
        </svg>
      )}

      <h3>By recipe</h3>
      {k.by_recipe.length === 0 ? (
        <p className="muted">No runs yet.</p>
      ) : (
        <table className="kpi-table">
          <thead>
            <tr><th>Recipe</th><th>Sessions</th><th>Spend</th></tr>
          </thead>
          <tbody>
            {k.by_recipe.map((r) => (
              <tr key={r.name}>
                <td>{r.name}</td>
                <td>{r.sessions}</td>
                <td>${r.cost_usd.toFixed(2)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}
