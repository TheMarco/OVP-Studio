import { useRef, useState } from 'react';

const W = 200, H = 140, DEFAULTS = [0.42, 0, 0.58, 1];
const clamp = (v: number) => Math.min(1, Math.max(0, Number.isFinite(v) ? v : 0));
const X = (x: number) => clamp(x) * W;
const Y = (y: number) => (1 - clamp(y)) * H;

function Coordinate({ label, value, update }: { label: string; value: number; update: (v: number) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <label style={{ display: 'flex', alignItems: 'center', gap: 4, fontSize: 12 }}>
      {label}
      <input aria-label={label} type="number" min={0} max={1} step={0.01}
        value={draft ?? Number(value.toFixed(2))} style={{ width: '100%', minWidth: 0, flex: 1 }}
        onChange={({ currentTarget }) => {
          // A leading decimal point temporarily reads as an empty number input.
          setDraft(currentTarget.value);
          if (Number.isFinite(currentTarget.valueAsNumber)) update(clamp(currentTarget.valueAsNumber));
        }}
        onBlur={() => setDraft(null)}
        onKeyDown={e => { if (e.key === 'Enter') e.currentTarget.blur(); }} />
    </label>
  );
}

export function BezierEditor({ points, onChange }: { points: number[]; onChange: (p: number[]) => void }) {
  const cur = [0, 1, 2, 3].map(i => clamp(points[i] ?? DEFAULTS[i]));
  const [drag, setDrag] = useState<number | null>(null);
  const svgRef = useRef<SVGSVGElement>(null);
  const set = (i: number, x: number, y: number) => {
    const next = [...cur]; next[i * 2] = clamp(x); next[i * 2 + 1] = clamp(y);
    onChange(next);
  };
  const fromEvent = (e: React.PointerEvent) => {
    const r = svgRef.current!.getBoundingClientRect();
    return { x: clamp((e.clientX - r.left) / r.width), y: clamp(1 - (e.clientY - r.top) / r.height) };
  };
  const nudge = (i: number, dx: number, dy: number) => set(i, cur[i * 2] + dx, cur[i * 2 + 1] + dy);
  const labels = ['X1', 'Y1', 'X2', 'Y2'];
  return (
    <div style={{ width: "100%", maxWidth: 260, padding: 8, boxSizing: "border-box" }}>
      <svg ref={svgRef} viewBox={`0 0 ${W} ${H}`} width="100%" role="group" aria-label="Cubic timing curve"
        style={{ overflow: 'visible', background: '#131519', borderRadius: 6, touchAction: 'none' }}
        onPointerMove={e => { if (drag !== null) { const p = fromEvent(e); set(drag, p.x, p.y); } }}
        onLostPointerCapture={() => setDrag(null)} onPointerCancel={() => setDrag(null)}>
        {[0.25, 0.5, 0.75].map(g => (
          <g key={g} stroke="currentColor" opacity={0.14} strokeWidth={1}>
            <line x1={X(g)} y1={0} x2={X(g)} y2={H} />
            <line x1={0} y1={Y(g)} x2={W} y2={Y(g)} />
          </g>
        ))}
        <line x1={0} y1={H} x2={W} y2={0} stroke="currentColor" opacity={0.2} strokeDasharray="3 3" strokeWidth={1} />
        <path d={`M0 ${H} C ${X(cur[0])} ${Y(cur[1])} ${X(cur[2])} ${Y(cur[3])} ${W} 0`} stroke="#2cddbb" fill="none" strokeWidth={1.8} />
        <line x1={0} y1={H} x2={X(cur[0])} y2={Y(cur[1])} stroke="currentColor" opacity={0.45} strokeWidth={1} />
        <line x1={W} y1={0} x2={X(cur[2])} y2={Y(cur[3])} stroke="currentColor" opacity={0.45} strokeWidth={1} />
        <circle cx={0} cy={H} r={3} fill="currentColor" />
        <circle cx={W} cy={0} r={3} fill="currentColor" />
        {[0, 1].map(i => (
          <circle key={i} cx={X(cur[i * 2])} cy={Y(cur[i * 2 + 1])} r={6} fill="#2cddbb" stroke="#fff" strokeWidth={1.5}
            style={{ cursor: 'grab' }} tabIndex={0} role="slider" aria-label={i ? 'Handle 2' : 'Handle 1'}
            aria-valuenow={cur[i * 2]} aria-valuemin={0} aria-valuemax={1} aria-valuetext={`${cur[i * 2].toFixed(2)}, ${cur[i * 2 + 1].toFixed(2)}`}
            onPointerDown={e => { e.currentTarget.setPointerCapture(e.pointerId); setDrag(i); }}
            onPointerUp={() => setDrag(null)}
            onKeyDown={e => {
              const s = e.shiftKey ? 0.1 : 0.01;
              if (e.key === 'ArrowLeft') { e.preventDefault(); nudge(i, -s, 0); }
              else if (e.key === 'ArrowRight') { e.preventDefault(); nudge(i, s, 0); }
              else if (e.key === 'ArrowUp') { e.preventDefault(); nudge(i, 0, s); }
              else if (e.key === 'ArrowDown') { e.preventDefault(); nudge(i, 0, -s); }
            }} />
        ))}
      </svg>
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 4, marginTop: 6 }}>
        {cur.map((v, i) => (
          <Coordinate key={i} label={labels[i]} value={v}
            update={n => { const next = [...cur]; next[i] = n; onChange(next); }} />
        ))}
      </div>
    </div>
  );
}
