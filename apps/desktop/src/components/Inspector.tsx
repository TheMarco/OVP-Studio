import { useEffect, useState } from 'react';
import { formatRationalSeconds } from '../timecode';
import type { Clip, InspectorRegistry, Sequence } from '../types';

interface InspectorProps {
  sequence: Sequence;
  selection: string[];
  clipId: string | null;
  clip: Clip | null;
  registry: InspectorRegistry;
  onAddEffect: (clipId: string, effectType: string) => void;
  onUpdateParam: (clipId: string, effectId: string, param: string, value: number) => void;
  onRemoveEffect: (clipId: string, effectId: string) => void;
  onPlayback?: (id:string, freeze:boolean) => void;
  onRoute?: (track:string, changes:{output?:string;layout?:string;matrix?:number[][]}) => void;
  onRenameClip: (clipId: string, name: string) => void;
  onToggleEnable: (clipId: string, enabled: boolean) => void;
}

function EffectNumber({id,min,max,step,mixed,value,source,commit}:{
  source:string; id:string; min:number; max:number; step:number; mixed:boolean; value:number; commit:(n:number)=>void;
}) {
  const [draft,setDraft]=useState<{source:string; text:string}>();
  // If the underlying selection changes while typing, discard the old draft.
  useEffect(()=>setDraft(undefined),[source]);
  const shown=mixed ? '' : String(Number(value.toFixed(3)));
  return <input id={id} type="number" className="text-input mono effect-number"
    min={min} max={max} step={step} placeholder={mixed?'Mixed':undefined}
    value={draft?.source===source ? draft.text : shown}
    onChange={e=>setDraft({source,text:e.currentTarget.value})}
    onKeyDown={e=>{
      if(e.key==='ArrowUp'||e.key==='ArrowDown'){
        e.preventDefault();
        const input=e.currentTarget;
        if(e.key==='ArrowUp') input.stepUp(); else input.stepDown();
        setDraft(undefined);
        const n=input.valueAsNumber;
        if(Number.isFinite(n) && n>=min && n<=max && (mixed || n!==Number(shown)))commit(n);
      } else if(e.key==='Enter' || e.key==='Escape'){
        e.preventDefault();
        if(e.key==='Escape') e.currentTarget.value=shown;
        e.currentTarget.blur();
      }
    }}
    onBlur={e=>{
      const n=e.currentTarget.valueAsNumber;
      setDraft(undefined);
      if(draft?.source===source && Number.isFinite(n) && n>=min && n<=max && (mixed || n!==Number(shown)))commit(n);
    }}/>;
}

export function Inspector({
  sequence,
  selection,
  clipId,
  clip,
  registry,
  onAddEffect,
  onUpdateParam,
  onRemoveEffect,
  onRenameClip,
  onPlayback,
  onRoute,
  onToggleEnable,
}: InspectorProps) {
  const [selectedAddFx, setSelectedAddFx] = useState<string>('');
  const [showJson, setShowJson] = useState(false);

  if (!clip || !clipId) {
    return (
      <div className="card">
        <strong style={{ fontSize: '13px' }}>No clip selected</strong>
        <p style={{ margin: 0, color: 'var(--text-secondary)', fontSize: '12px' }}>
          Select any clip in the timeline or accessible list view to inspect properties, rational sourceIn, and registry-driven effects from{' '}
          <code className="mono">schemas/inspector.json</code>.
        </p>
      </div>
    );
  }

  const track = sequence.tracks[clip.trackId];
  const isAudio = track?.kind === 'audio';
  // Numeric inputs in this editor replace a curve. Keep the guide on
  // ordinary controls, away from automation and multi-clip edits.
  const multiple = selection.includes(clipId) && selection.length > 1;
  const grade = clip.effectOrder.find(id => {
    const effect = clip.effects[id];
    return effect?.type === 'color.grade' && effect.enabled !== false &&
      !Object.values(effect.params).some(x=>x !== null && typeof x === 'object');
  });
  // The portable inspector can adjust an existing LUT. Creating one also
  // requires a .cube path, which the generic numeric form cannot supply.
  const eligibleEffects = Object.entries(registry).filter(([kind, spec]) =>
    kind !== 'color.lut' && spec.target === (isAudio ? 'audio' : 'video')
  );
  const addType = selectedAddFx && eligibleEffects.some(([k]) => k === selectedAddFx)
    ? selectedAddFx
    : eligibleEffects[0]?.[0] ?? '';

  return (
    <>
      <div className="card">
        <div className="card-title-row">
          <strong className="mono">{clipId}</strong>
          <span className={`pill ${isAudio ? 'pill-audio' : 'pill-committed'}`}>
            {isAudio ? 'Audio (48 kHz samples)' : 'Video (frames)'}
          </span>
        </div>

        <div className="field-group">
          <label htmlFor="insp-clip-name" className="field-label">
            Clip Name
          </label>
          <input
            id="insp-clip-name"
            type="text"
            className="text-input"
            defaultValue={clip.name}
            key={`${clipId}:${clip.name}`}
            onBlur={(e) => {
              const v = e.target.value.trim();
              if (v && v !== clip.name) onRenameClip(clipId, v);
            }}
          />
        </div>

        <div className="meta-grid">
          <span className="meta-label">Track</span>
          <span className="meta-val">
            {clip.trackId} ({track?.name})
          </span>
          <span className="meta-label">Start / Len</span>
          <span className="meta-val">
            {clip.start.toLocaleString()} / {clip.length.toLocaleString()} {isAudio ? 'samples' : 'frames'}
          </span>
          <span className="meta-label">Source In</span>
          <span className="meta-val">{formatRationalSeconds(clip.sourceIn)}</span>
          <span className="meta-label">Speed</span>
          <span className="meta-val">
            {clip.speed.n}/{clip.speed.d}×
          </span>
          <span className="meta-label">Link Group</span>
          <span className="meta-val">{clip.linkGroup ?? 'unlinked'}</span>
        </div>
        {onPlayback && track?.kind === 'video' && ['asset','sequence'].includes(clip.source.kind) &&
          <div data-help="playback-speed" style={{display:'flex',gap:6,flexWrap:'wrap'}}>
            <button data-help="reverse" className="btn btn-sm" type="button" onClick={() => onPlayback(clipId,false)}>
              {clip.speed.n === 0 ? 'Resume 1×' : clip.speed.n < 0 ? 'Play forward' : 'Reverse video'}
            </button>
            <button className="btn btn-sm" type="button" data-help="freeze" onClick={() => onPlayback(clipId,true)}>Freeze at playhead</button>
          </div>}
        {onRoute && isAudio && <select aria-label="Track routing" className="btn btn-sm" value="" onChange={event => {
          const value = event.target.value;
          if (value === 'mono' || value === 'stereo') onRoute(clip.trackId,{layout:value});
          else if (value === 'swap' || value === 'reset') onRoute(clip.trackId,{matrix:value === 'swap' ? [[0,1],[1,0]] : [[1,0],[0,1]]});
          else onRoute(clip.trackId,{output:value});
        }}>
          <option value="" disabled>Track routing…</option>
          {['master','dialogue','music','effects'].map(bus => <option key={bus} value={bus}>Route to {bus}</option>)}
          <option value="mono">Fold to mono</option><option value="stereo">Stereo</option>
          <option value="swap">Swap left and right</option><option value="reset">Reset channel matrix</option>
        </select>}

        <div style={{ display: 'flex', gap: '8px', alignItems: 'center', marginTop: '4px' }}>
          <button
            type="button"
            className={`btn btn-sm ${clip.enabled ? 'btn-primary' : ''}`}
            data-help="clip-enable" onClick={() => onToggleEnable(clipId, !clip.enabled)}
          >
            {clip.enabled ? 'Enabled' : 'Disabled'}
          </button>
          <button type="button" className="btn btn-sm" onClick={() => setShowJson((s) => !s)}>
            {showJson ? 'Hide Entity JSON' : 'Inspect Entity JSON'}
          </button>
        </div>

        {showJson && <pre className="code-block">{JSON.stringify(clip, null, 2)}</pre>}
      </div>

      <div className="card">
        <div data-help={multiple ? "effects-many" : "effects"} className="card-title-row">
          <span className="panel-title">Effects (schemas/inspector.json)</span>
          <span className="pill">{clip.effectOrder.length} active</span>
        </div>

        <div data-help={!multiple && !isAudio && !grade ? 'grade-add' : undefined} style={{ display: 'grid', gridTemplateColumns: '1fr auto', gap: '6px' }}>
          <label htmlFor="add-effect-select" className="sr-only">
            Choose effect to add
          </label>
          <select
            id="add-effect-select"
            className="select-input mono"
            value={addType}
            onChange={(e) => setSelectedAddFx(e.target.value)}
          >
            {eligibleEffects.map(([fxType, spec]) => (
              <option key={fxType} value={fxType}>
                {fxType} (v{spec.version})
              </option>
            ))}
          </select>
          <button
            type="button"
            className="btn btn-sm btn-primary"
            disabled={!addType}
            onClick={() => addType && onAddEffect(clipId, addType)}
          >
            + Add
          </button>
        </div>

        {clip.effectOrder.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
            No effects on this clip yet. Add a built-in linear-light or audio gain effect above.
          </div>
        ) : (
          clip.effectOrder.map((fxId) => {
            const fx = clip.effects[fxId];
            if (!fx) return null;
            const spec = registry[fx.type];
            return (
              <div key={fxId} data-help={grade === fxId ? 'color' : undefined} className="card" style={{ background: 'var(--bg-surface)' }}>
                <div className="card-title-row">
                  <strong className="mono" style={{ fontSize: '12px' }}>
                    {fx.type}
                  </strong>
                  <button
                    type="button"
                    className="btn btn-sm btn-danger"
                    onClick={() => onRemoveEffect(clipId, fxId)}
                  >
                    Remove
                  </button>
                </div>

                {spec &&
                  Object.entries(spec.controls).map(([paramKey, ctrl]) => {
                    const ordinal = clip.effectOrder.filter(id => clip.effects[id].type === fx.type).indexOf(fxId);
                    const values = selection.flatMap(id => {
                      const c = sequence.clips[id];
                      const key = c?.effectOrder.filter(k => c.effects[k].type === fx.type)[ordinal];
                      return key ? [JSON.stringify(c.effects[key].params[paramKey] ?? ctrl.default)] : [];
                    });
                    const mixed = new Set(values).size > 1;
                    const rawVal = fx.params[paramKey];
                    const plain = !multiple && fx.enabled !== false && fxId !== 'ovp_level' && !fxId.startsWith('duck_') &&
                      (rawVal === undefined || typeof rawVal === 'number');
                    const numeric = typeof rawVal === 'number' ? rawVal : ctrl.default;
                    const inputId = `fx-${fxId}-${paramKey}`;
                    const sliderMin = Math.max(ctrl.min, paramKey === 'stops' ? -4 : paramKey === 'scale' ? 0.1 : paramKey === 'rotation' ? -180 : ctrl.min);
                    const sliderMax = Math.min(ctrl.max, paramKey === 'stops' ? 4 : paramKey === 'scale' ? 3 : paramKey === 'rotation' ? 180 : ctrl.max);
                    return (
                      <div key={paramKey} className="control-row"
                        data-help={!plain ? undefined : grade === fxId && ['temp','tint','saturation','contrast','liftR','gammaR','gainR'].includes(paramKey)
                          ? 'grade-' + paramKey.replace(/R$/,'') : 'fx:' + fx.type + ':' + paramKey}>
                        <div className="control-head">
                          <label htmlFor={inputId} style={{ color: 'var(--text-secondary)' }}>
                            {paramKey}{mixed ? ' · Mixed' : ''}{values.length > 1 ? ' × ' + values.length : ''}
                          </label>
                          <span className="mono" style={{ color: 'var(--text-muted)' }}>
                            {ctrl.unit}
                          </span>
                        </div>
                        <div className="control-inputs">
                          <input
                            type="range"
                            aria-label={`${fx.type} ${paramKey} slider`}
                            min={sliderMin}
                            max={sliderMax}
                            step={ctrl.step}
                            value={numeric}
                            onChange={(e) => onUpdateParam(clipId, fxId, paramKey, Number(e.target.value))}
                          />
                          <EffectNumber source={JSON.stringify([clipId,selection,numeric,values])}
                            id={inputId} min={ctrl.min} max={ctrl.max} step={ctrl.step}
                            mixed={mixed} value={numeric}
                            commit={n=>onUpdateParam(clipId,fxId,paramKey,n)}/>
                        </div>
                      </div>
                    );
                  })}
              </div>
            );
          })
        )}
      </div>
    </>
  );
}
