import { type Collaborator, collaboratorColor } from './CollaborationBar';
import { ClipDrag, type DragHandle } from '../clipDrag';
import type { TimelineView } from './ProjectWorkspace';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { clipFrameBounds, formatSmpte, sampleToFrame } from '../timecode';
import type { Sequence, Transaction, WaveformTile } from '../types';

interface TimelineProps {
  cutLabel: string;
  tabView: {timeline?: TimelineView};
  sequence: Sequence;
  offlineAssets?: string[];
  frame: number;
  totalFrames: number;
  inFrame: number | null;
  outFrame: number | null;
  selection: string[];
  selectedClipId: string | null;
  waveforms: Record<string, WaveformTile>;
  editMode: 'ripple' | 'place';
  snapEnabled: boolean;
  beatSnap?: string;
  showDraftOverlay: boolean;
  activeProposalTx: Transaction | null;
  onSelectClip: (clipId: string, extend?: boolean) => void;
  onSeek: (frame: number) => void;
  onToggleEditMode: () => void;
  onToggleSnap: () => void;
  onToggleDraftOverlay: () => void;
  onSplitAtPlayhead: () => void;
  onMoveClip: (clipId: string, deltaFrames: number, transactionId: string) => Promise<void>;
  onGesture: (ids: string[]) => DragHandle;
  participants: Collaborator[];
  previewRevision?: number;
  onTrimClip: (clipId: string, edge: 'head' | 'tail', deltaFrames: number) => void;
  onDeleteClip: (clipId: string) => void;
  onCloseGap?: (clipId:string)=>void;
  onToggleTrackState: (trackId: string, field: 'enabled' | 'locked') => void;
}

export function Timeline({
  cutLabel,
  tabView,
  offlineAssets = [],
  sequence,
  frame,
  totalFrames,
  inFrame,
  outFrame,
  selection,
  selectedClipId,
  waveforms,
  editMode,
  snapEnabled,
  beatSnap='Beats',
  showDraftOverlay,
  activeProposalTx,
  onSelectClip,
  onSeek,
  onToggleEditMode,
  onToggleSnap,
  onToggleDraftOverlay,
  onSplitAtPlayhead,
  onTrimClip,
  onMoveClip,
  onGesture,
  participants,
  previewRevision,
  onDeleteClip,
  onCloseGap,
  onToggleTrackState,
}: TimelineProps) {
  const [pxPerFrame, setPxPerFrame] = useState(tabView.timeline?.zoom ?? 3.2);
  const [viewMode, setViewMode] = useState<'canvas' | 'list'>(tabView.timeline?.mode ?? 'canvas');
  const [scrollLeft, setScrollLeft] = useState(tabView.timeline?.left ?? 0);
  const scrollRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (scrollRef.current && tabView.timeline) scrollRef.current.scrollLeft = tabView.timeline.left;
  },[tabView,viewMode]);
  useLayoutEffect(() => {
    tabView.timeline = { zoom:pxPerFrame, mode:viewMode, left:scrollLeft };
  },[tabView,pxPerFrame,viewMode,scrollLeft]);

  // The commit closure retains the selection, snapshot and revision at pointer-down.
  // A quick release can arrive before React paints the last pointer move.
  type Drag = { id: string; delta: number; group?: string; commit: TimelineProps['onMoveClip'];
    handle: ClipDrag; element: HTMLDivElement };
  const [drag, setDrag] = useState<Drag | null>(null);
  const pointer = useRef<Drag | null>(null);
  function updateDrag(next: Drag) {
    pointer.current = next;
    setDrag(next);
  }
  function cancelDrag() {
    void pointer.current?.handle.finish();
    pointer.current = null;
    setDrag(null);
  }
  useLayoutEffect(() => () => { void pointer.current?.handle.finish(); pointer.current = null; }, []);
  useEffect(() => {
    if (!drag) return;
    const cancel = (e: KeyboardEvent) => { if (e.key === 'Escape') cancelDrag(); };
    window.addEventListener('keydown', cancel);
    return () => window.removeEventListener('keydown', cancel);
  }, [drag?.id]);
  // The editor can receive a fresh snapshot between a press and the first
  // three pixels of movement. Keep the captured clip across unrelated saves.
  useLayoutEffect(() => { cancelDrag(); }, [cutLabel, tabView, viewMode]);
  // Scrolling or zooming can remove the captured element without changing
  // the sequence. A detached clip won't receive the final pointer event.
  useLayoutEffect(() => {
    const active = pointer.current;
    if (!active) return;
    const clip = sequence.clips[active.id];
    if (!active.element.isConnected || !clip || sequence.tracks[clip.trackId]?.locked) cancelDrag();
  });

  const canvasWidth = Math.max(960, Math.ceil((totalFrames + 48) * pxPerFrame));

  // Extract proposed trim overlays (diagonal hatching for removed frames + solid amber proposed edge)
  const proposedOverlays = useMemo(() => {
    const out: Array<{
      trackId: string;
      clipId: string;
      hatchStartFrame: number;
      hatchEndFrame: number;
      proposedEdgeFrame: number;
    }> = [];
    if (!showDraftOverlay || !activeProposalTx) return out;
    for (const raw of activeProposalTx.operations) {
      const op = raw as Record<string, unknown>;
      if (op.op === 'clip.trim') {
        const cid = String(op.clipId);
        const clip = sequence.clips[cid];
        if (!clip) continue;
        const tr = sequence.tracks[clip.trackId];
        if (!tr) continue;
        const bounds = clipFrameBounds(clip, sequence);
        const deltaRaw = Number(op.delta);
        const deltaF = tr.kind === 'audio' ? sampleToFrame(deltaRaw, sequence.fps) : deltaRaw;
        if (op.edge === 'tail' && deltaF < 0) {
          out.push({
            trackId: clip.trackId,
            clipId: cid,
            hatchStartFrame: bounds.endFrame + deltaF,
            hatchEndFrame: bounds.endFrame,
            proposedEdgeFrame: bounds.endFrame + deltaF,
          });
        } else if (op.edge === 'head' && deltaF > 0) {
          out.push({
            trackId: clip.trackId,
            clipId: cid,
            hatchStartFrame: bounds.startFrame,
            hatchEndFrame: bounds.startFrame + deltaF,
            proposedEdgeFrame: bounds.startFrame + deltaF,
          });
        }
      }
    }
    return out;
  }, [showDraftOverlay, activeProposalTx, sequence]);

  // Viewport culling window in frames so large sequences stay responsive
  const viewportWidth = scrollRef.current?.clientWidth ?? 1280;
  const visibleMinFrame = Math.max(0, Math.floor(scrollLeft / pxPerFrame) - 48);
  const visibleMaxFrame = Math.ceil((scrollLeft + viewportWidth) / pxPerFrame) + 48;

  const targets = useMemo(() => {
    const byClip = new Map<string, Collaborator[]>();
    for (const agent of participants) {
      for (const id of agent.clipIds) {
        const list = byClip.get(id) ?? [];
        list.push(agent);
        byClip.set(id, list);
      }
    }
    return byClip;
  }, [participants]);
  const activityFor = (id: string) => (targets.get(id) ?? []).map(agent => {
    const hint = previewRevision != null && agent.previewRevision === previewRevision && !agent.paused
      ? agent.preview.find(item => item.clipId === id) : undefined;
    return [agent.label, agent.paused ? 'Paused' : agent.task,
      hint && `Pending on ${hint.trackId} from frame ${hint.startFrame} through ${hint.endFrame - 1}`,
    ].filter(Boolean).join(' · ');
  }).join('. ');
  const ranged = participants.filter(c => c.startFrame != null && c.endFrame != null);
  const stripe = Math.min(3, 12 / Math.max(1, ranged.length));
  const pending = participants.filter(c => !c.paused && previewRevision != null && c.previewRevision === previewRevision);

  // All clips sorted chronologically for accessible list view
  const markers = useMemo(()=>Object.entries(sequence.markers??{}).filter(([id])=>id.startsWith('music_beat_')).map(([,m])=>m),[sequence]);
  const beats = useMemo(()=>markers.filter(m=>beatSnap==='Beats'||(beatSnap==='Bars'&&m.label.startsWith('Bar '))),[markers,beatSnap]);
  const sortedClips = useMemo(() => {
    return Object.entries(sequence.clips)
      .map(([id, clip]) => ({ id, clip, bounds: clipFrameBounds(clip, sequence) }))
      .sort((a, b) => a.bounds.startFrame - b.bounds.startFrame || a.id.localeCompare(b.id));
  }, [sequence]);

  const {gapBefore,linkedStarts}=useMemo(()=>{
    const last=new Map<string,number>(),gapBefore=new Map<string,number>(),linkedStarts=new Map<string,number>();
    for(const {id,clip,bounds} of sortedClips){
      const previous=last.get(clip.trackId)??0;
      if(bounds.startFrame>previous)gapBefore.set(id,bounds.startFrame-previous);
      last.set(clip.trackId,bounds.endFrame);
      if(clip.linkGroup&&!linkedStarts.has(clip.linkGroup))linkedStarts.set(clip.linkGroup,bounds.startFrame);
    }
    return {gapBefore,linkedStarts};
  },[sortedClips]);

  const handleRulerPointer = (clientX: number, bypass = false) => {
    const el = scrollRef.current;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const x = clientX - rect.left + el.scrollLeft;
    let target = Math.max(0, Math.min(totalFrames, Math.round(x / pxPerFrame)));
    if (snapEnabled && !bypass) {
      let best = 6;
      for (const m of beats) {
        const distance = Math.abs(m.frame*pxPerFrame-x);
        if (distance<=best) {best=distance;target=m.frame}
      }
      for (const item of sortedClips) {
        for (const edge of [item.bounds.startFrame, item.bounds.endFrame]) {
          const distance = Math.abs(edge * pxPerFrame - x);
          if (distance <= best) { best = distance; target = edge; }
        }
      }
    }
    onSeek(target);
  };

  const tickStep = pxPerFrame >= 5 ? 12 : 24;
  const ticks: number[] = [];
  for (let f = 0; f <= totalFrames + 24; f += tickStep) {
    ticks.push(f);
  }

  return (
    <section className="timeline-region" aria-label="Sequence Timeline" data-help="timeline">
      <div data-guide-host="timeline"/>
      <div className="timeline-toolbar">
        <div className="toolbar-group">
          <h2 className="panel-title" title={sequence.name}>Timeline • {cutLabel}</h2>
          <button
            type="button"
            className={`btn btn-sm ${editMode === 'ripple' ? 'btn-primary' : ''}`}
            data-help="edit-mode-toggle" onClick={onToggleEditMode}
            title="Toggle Ripple vs Place edit mode"
          >
            Mode: {editMode === 'ripple' ? 'Ripple' : 'Place'}
          </button>
          <button
            type="button"
            className={`btn btn-sm ${snapEnabled ? 'btn-active' : ''}`}
            data-help="snap" onClick={onToggleSnap}
            title="Toggle cut snapping (S)"
          >
            Snap: {snapEnabled ? 'On' : 'Off'}
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!selectedClipId}
            onClick={onSplitAtPlayhead}
            data-help="split" title="Split selected clip at playhead (B)"
          >
            Split at Playhead (B)
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!selectedClipId}
            data-help="trim-tail" onClick={() => selectedClipId && onTrimClip(selectedClipId, 'tail', -12)}
          >
            Trim Tail -12f
          </button>
          <button
            type="button"
            className="btn btn-sm"
            disabled={!selectedClipId}
            onClick={() => selectedClipId && onTrimClip(selectedClipId, 'tail', 12)}
          >
            Extend Tail +12f
          </button>
          <button
            type="button"
            className="btn btn-sm btn-danger"
            disabled={!selectedClipId}
            data-help="remove-clip" onClick={() => selectedClipId && onDeleteClip(selectedClipId)}
          >
            Remove
          </button>
        </div>

        <div className="toolbar-group">
          {activeProposalTx && (
            <button
              type="button"
              className={`btn btn-sm ${showDraftOverlay ? 'btn-pending' : ''}`}
              onClick={onToggleDraftOverlay}
            >
              Draft Overlay: {showDraftOverlay ? 'Visible' : 'Hidden'}
            </button>
          )}

          {viewMode === 'canvas' && (
            <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
              <label htmlFor="timeline-zoom" style={{ fontSize: '11px', color: 'var(--text-secondary)' }}>
                Zoom
              </label>
              <input
                data-help="zoom" id="timeline-zoom"
                type="range"
                min={1.5}
                max={12}
                step={0.5}
                value={pxPerFrame}
                onChange={(e) => setPxPerFrame(Number(e.target.value))}
                style={{ width: '90px' }}
              />
            </div>
          )}

          <div role="group" aria-label="Timeline view mode" style={{ display: 'flex', gap: '4px' }}>
            <button
              type="button"
              className={`btn btn-sm ${viewMode === 'canvas' ? 'btn-active' : ''}`}
              data-help="tracks-view" onClick={() => setViewMode('canvas')}
            >
              Tracks
            </button>
            <button
              type="button"
              className={`btn btn-sm ${viewMode === 'list' ? 'btn-active' : ''}`}
              onClick={() => setViewMode('list')}
            >
              Accessible List
            </button>
          </div>
        </div>
      </div>

      {viewMode === 'list' ? (
        <div className="list-view-wrap">
          <table className="a11y-table">
            <caption className="sr-only">
              Accessible keyboard list of all sequence clips sorted by start time
            </caption>
            <thead>
              <tr>
                <th scope="col">Clip ID</th>
                <th scope="col">Name</th>
                <th scope="col">Track</th>
                <th scope="col">Start (TC)</th>
                <th scope="col">End (TC)</th>
                <th scope="col">Native Units</th>
                <th scope="col">Effects</th>
                <th scope="col">Actions</th>
              </tr>
            </thead>
            <tbody>
              {sortedClips.map(({ id, clip, bounds }) => {
                const tr = sequence.tracks[clip.trackId];
                const isSelected = selection.includes(id);
                return (
                  <tr
                    key={id}
                    aria-selected={isSelected}
                    tabIndex={0}
                    onClick={(e) => {
                      onSelectClip(id, e.metaKey || e.ctrlKey || e.shiftKey);
                      onSeek(bounds.startFrame);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        onSelectClip(id, e.metaKey || e.ctrlKey || e.shiftKey);
                        onSeek(bounds.startFrame);
                      }
                    }}
                  >
                    <td className="mono">{id}
                      {targets.has(id) && <span title={activityFor(id)}>
                        {targets.get(id)?.map(agent => <span key={agent.runId} aria-hidden style={{color: collaboratorColor(agent)}}> ●</span>)}
                        <span className="sr-only"> {activityFor(id)}</span>
                      </span>}
                    </td>
                    <td>{clip.source.kind === 'asset' && offlineAssets.includes(clip.source.assetId) ? 'Offline · ' : ''}{clip.name}</td>
                    <td>
                      <span className={`pill ${tr?.kind === 'audio' ? 'pill-audio' : 'pill-committed'}`}>
                        {clip.trackId} • {tr?.name}
                      </span>
                    </td>
                    <td className="mono">{formatSmpte(bounds.startFrame, sequence.fps)}</td>
                    <td className="mono">{formatSmpte(bounds.endFrame, sequence.fps)}</td>
                    <td className="mono">
                      {clip.start.toLocaleString()} + {clip.length.toLocaleString()}{' '}
                      {tr?.kind === 'audio' ? 'samples' : 'frames'}
                    </td>
                    <td className="mono">
                      {clip.effectOrder.map((eid) => clip.effects[eid]?.type).join(', ') || '—'}
                    </td>
                    <td>
                      <div style={{ display: 'flex', gap: '6px' }}>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={(e) => {
                            e.stopPropagation();
                            onTrimClip(id, 'tail', -12);
                          }}
                        >
                          -12f
                        </button>
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={(e) => {
                            e.stopPropagation();
                            onTrimClip(id, 'tail', 12);
                          }}
                        >
                          +12f
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="timeline-body">
          <div className="track-headers" data-help="track-lock">
            <div className="ruler-corner">
              <span>TRACK</span>
              <span>UNITS</span>
            </div>
            {sequence.trackOrder.map((tid) => {
              const tr = sequence.tracks[tid];
              if (!tr) return null;
              return (
                <div key={tid} className="track-header-row">
                  <div className="card-title-row">
                    <strong style={{ fontSize: '12px' }}>
                      {tid.toUpperCase()} {tr.name}
                    </strong>
                    <span className="mono" style={{ fontSize: '10px', color: 'var(--text-muted)' }}>
                      {tr.kind === 'audio' ? '48k' : 'fps'}
                    </span>
                  </div>
                  <div style={{ display: 'flex', gap: '4px' }}>
                    <button
                      type="button"
                      className={`btn btn-sm ${tr.enabled ? 'btn-active' : ''}`}
                      onClick={() => onToggleTrackState(tid, 'enabled')}
                    >
                      {tr.enabled ? 'On' : 'Mute'}
                    </button>
                    <button
                      type="button"
                      className={`btn btn-sm ${tr.locked ? 'btn-danger' : ''}`}
                      aria-label={'Lock '+tr.name}
                      aria-pressed={tr.locked}
                      title={tr.locked?'Unlock this track to edit it':'Lock this track to protect it from edits'}
                      onClick={() => onToggleTrackState(tid, 'locked')}
                    >
                      {tr.locked ? 'Locked' : 'Lock'}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>

          <div
            ref={scrollRef}
            className="timeline-scroll"
            onScroll={(e) => setScrollLeft(e.currentTarget.scrollLeft)}
          >
            <div style={{ width: `${canvasWidth}px`, position: 'relative', minHeight: '100%' }}>
              {/* Ruler */}
              <div
                className="timeline-ruler" data-help="ruler"
                onMouseDown={(e) => {
                  handleRulerPointer(e.clientX, e.altKey);
                  const onMove = (ev: MouseEvent) => handleRulerPointer(ev.clientX, ev.altKey);
                  const onUp = () => {
                    window.removeEventListener('mousemove', onMove);
                    window.removeEventListener('mouseup', onUp);
                  };
                  window.addEventListener('mousemove', onMove);
                  window.addEventListener('mouseup', onUp);
                }}
              >
                {inFrame !== null && outFrame !== null && outFrame > inFrame && (
                  <div
                    className="inout-span"
                    style={{
                      left: `${inFrame * pxPerFrame}px`,
                      width: `${(outFrame - inFrame) * pxPerFrame}px`,
                    }}
                  />
                )}
                {ranged.map((c, row) => {
                  const left = c.startFrame! * pxPerFrame;
                  const right = Math.min(canvasWidth, c.endFrame! * pxPerFrame);
                  return right > left && <i key={c.actor} aria-hidden className="agent-range" style={{
                    bottom: row * stripe, height: stripe, left, width: right - left,
                    background: collaboratorColor(c), opacity: c.paused ? 0.45 : 1,
                  }} />;
                })}
                {Object.entries(sequence.markers??{}).filter(([id])=>!id.startsWith("music_")).map(([id,m])=>
                  <i key={id} title={m.label} style={{position:"absolute",top:0,left:m.frame*pxPerFrame,height:5,width:Math.max(3,m.length*pxPerFrame),background:m.kind==="chapter"?"#efa945":"#b096ff"}}/>)}
                {markers.map((m,i)=><i key={'beat'+i} className={'music-tick'+(m.label.startsWith('Bar ')?' bar':'')} style={{left:m.frame*pxPerFrame}}/>)}
                {ticks.map((f) => (
                  <div key={f} className="ruler-tick" style={{ left: `${f * pxPerFrame}px` }}>
                    {formatSmpte(f, sequence.fps)}
                  </div>
                ))}
              </div>

              {/* Lanes */}
              {sequence.trackOrder.map((tid) => {
                const tr = sequence.tracks[tid];
                if (!tr) return null;
                const laneClips = sortedClips.filter(
                  ({ clip, bounds }) =>
                    clip.trackId === tid &&
                    bounds.endFrame >= visibleMinFrame &&
                    bounds.startFrame <= visibleMaxFrame
                );
                const laneOverlays = proposedOverlays.filter((o) => o.trackId === tid);

                return (
                  <div key={tid} className="track-lane">
                    {onCloseGap&&!tr.locked&&!drag&&laneClips.map(({id,clip,bounds})=>{
                      const gap=gapBefore.get(id)??0;
                      if(gap*pxPerFrame<=36)return null;
                      return <button type="button" key={'gap-'+id} title={'Close '+gap+' frame gap before '+clip.name}
                        aria-label={'Close gap before '+clip.name}
                        style={{position:'absolute',left:bounds.startFrame*pxPerFrame-31,top:'30%',width:24,padding:0}}
                        onClick={e=>{e.stopPropagation();onCloseGap(id)}}>⇥⇤</button>;
                    })}
                    {laneClips.map(({ id, clip, bounds }) => {
                      const relativeStart=bounds.startFrame-(linkedStarts.get(clip.linkGroup??"")??bounds.startFrame);
                      const moving = drag && (drag.id === id || (selection.includes(drag.id) && selection.includes(id)) || (drag.group && drag.group === clip.linkGroup));
                      const leftPx = (bounds.startFrame + (moving ? drag.delta : 0)) * pxPerFrame;
                      const widthPx = Math.max(14, (bounds.endFrame - bounds.startFrame) * pxPerFrame);
                      const agents = targets.get(id);
                      const isSelected = selection.includes(id);
                      const isAudio = tr.kind === 'audio';
                      const wfKey =
                        clip.source.kind === 'asset'
                          ? `${clip.source.assetId}:${clip.source.streamId}`
                          : '';
                      const wf = isAudio ? waveforms[wfKey] : undefined;

                      return (
                        <div
                          key={id}
                          className={`clip-block ${isAudio ? 'clip-audio' : ''} ${
                            isSelected ? 'clip-selected' : ''
                          } ${!clip.enabled || !tr.enabled ? 'clip-disabled' : ''}`}
                          style={{ left: `${leftPx}px`, width: `${widthPx}px` }}
                          role="button"
                          tabIndex={0}
                          aria-pressed={isSelected}
                          aria-label={`${clip.source.kind === 'asset' && offlineAssets.includes(clip.source.assetId) ? 'Offline · ' : ''}${clip.name} on ${tr.name}, ${bounds.endFrame - bounds.startFrame} frames${agents ? '. ' + activityFor(id) : ''}`}
                          onPointerDown={(e) => {
                            if (tr.locked || e.button !== 0 || pointer.current) return;
                            e.currentTarget.setPointerCapture(e.pointerId);
                            const handle = new ClipDrag(e.pointerId, e.clientX, () => {
                              const ids = new Set(selection.includes(id) ? selection : [id]);
                              if (clip.linkGroup) {
                                for (const [key, member] of Object.entries(sequence.clips)) {
                                  if (member.linkGroup === clip.linkGroup) ids.add(key);
                                }
                              }
                              return onGesture([...ids]);
                            });
                            updateDrag({ id, group: clip.linkGroup, delta: 0, commit: onMoveClip, handle, element: e.currentTarget });
                          }}
                          onPointerMove={(e) => {
                            const active = pointer.current;
                            if (active?.id !== id || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
                            if (active.handle.pointerId !== e.pointerId) return;
                            const offset = active.handle.move(e.clientX);
                            let delta = Math.round(offset / pxPerFrame);
                            if (delta && snapEnabled && !e.altKey) {
                              let distance = Infinity, correction = 0;
                              const test = (edge: number) => {
                                for (const at of [bounds.startFrame, bounds.endFrame]) {
                                  const adjust = edge - (at + delta);
                                  const pixels = Math.abs(adjust * pxPerFrame);
                                  if (pixels <= 6 && pixels < distance) {
                                    distance = pixels;
                                    correction = adjust;
                                  }
                                }
                              };
                              test(frame);
                              for (const m of beats) test(m.frame);
                              for (const other of sortedClips) {
                                if (other.id === id || (active.group && active.group === other.clip.linkGroup)) continue;
                                test(other.bounds.startFrame);
                                test(other.bounds.endFrame);
                              }
                              delta += correction;
                            }
                            updateDrag({ ...active, delta: Math.max(-bounds.startFrame, delta) });
                          }}
                          onPointerCancel={e => { if (pointer.current?.handle.pointerId === e.pointerId) cancelDrag(); }}
                          onLostPointerCapture={e => { if (pointer.current?.handle.pointerId === e.pointerId) cancelDrag(); }}
                          onPointerUp={e => {
                            const active = pointer.current;
                            if (active?.handle.pointerId !== e.pointerId) return;
                            pointer.current = null;
                            setDrag(null);
                            void active.handle.finish(active.id === id && active.delta
                              ? txId => active.commit(id, active.delta, txId)
                              : undefined);
                          }}
                          onClick={(e) => onSelectClip(id, e.metaKey || e.ctrlKey || e.shiftKey)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter' || e.key === ' ') {
                              e.preventDefault();
                              onSelectClip(id, e.metaKey || e.ctrlKey || e.shiftKey);
                            }
                          }}
                        >
                          {agents && <div className="agent-targets">
                            {agents.map(c => <i key={c.actor} aria-hidden
                              style={{background: collaboratorColor(c), opacity: c.paused ? 0.45 : 1}} />)}
                          </div>}
                          <div className="clip-top-row">
                            <span className="clip-name">
                              {clip.source.kind === 'asset' && offlineAssets.includes(clip.source.assetId) ? 'Offline · ' : ''}{clip.name}
                            </span>
                            <div style={{ display: 'flex', gap: '3px', flexShrink: 0 }}>
                              {clip.linkGroup && (
                                <span
                                  className="mono"
                                  style={{
                                    fontSize: '9px',
                                    padding: '0 4px',
                                    borderRadius: '3px',
                                    background: 'rgba(118,224,195,0.16)',
                                    color: 'var(--accent-committed)',
                                  }}
                                >
                                  <span title="Start relative to earliest linked clip">{relativeStart>0?`+${relativeStart}f`:"Linked"}</span>
                                </span>
                              )}
                              {clip.effectOrder.length > 0 && (
                                <span
                                  className="mono"
                                  style={{
                                    fontSize: '9px',
                                    padding: '0 4px',
                                    borderRadius: '3px',
                                    background: 'rgba(246,180,108,0.2)',
                                    color: 'var(--accent-pending)',
                                  }}
                                >
                                  FX×{clip.effectOrder.length}
                                </span>
                              )}
                            </div>
                          </div>

                          {wf && (
                            <div className="waveform-bars" aria-hidden="true">
                              {wf.peaks.slice(0, 48).map((pk, idx) => (
                                <div
                                  key={idx}
                                  className="waveform-bar"
                                  style={{ height: `${Math.max(8, Math.round(pk * 100))}%` }}
                                />
                              ))}
                            </div>
                          )}

                          <div className="clip-meta">
                            {id} • {bounds.endFrame - bounds.startFrame}f
                          </div>
                        </div>
                      );
                    })}

                    {pending.map((agent, row) => agent.preview.map(item => {
                      if (item.trackId !== tid || item.endFrame <= visibleMinFrame || item.startFrame > visibleMaxFrame) return null;
                      const left = item.startFrame * pxPerFrame;
                      const right = Math.min(canvasWidth, item.endFrame * pxPerFrame);
                      if (right <= left) return null;
                      const inset = 2 + (row % 6) * 2;
                      return <div key={agent.runId + ':' + item.clipId} className="agent-outline"
                        aria-label={`Pending ${agent.label} edit to ${item.clipId}, frames ${item.startFrame} through ${item.endFrame - 1}`}
                        style={{left, width: right - left, top: inset, bottom: inset, color: collaboratorColor(agent)}}>
                        {right - left > 66 && <span>Pending · {agent.label}</span>}
                      </div>;
                    }))}

                    {/* Proposed removed-frame hatching + solid amber boundary edge */}
                    {laneOverlays.map((ov) => (
                      <div key={`${ov.clipId}:${ov.proposedEdgeFrame}`}>
                        <div
                          className="proposal-removed-hatch"
                          title={`Pending proposal removes frames ${ov.hatchStartFrame}..${ov.hatchEndFrame}`}
                          style={{
                            left: `${ov.hatchStartFrame * pxPerFrame}px`,
                            width: `${Math.max(4, (ov.hatchEndFrame - ov.hatchStartFrame) * pxPerFrame)}px`,
                          }}
                        />
                        <div
                          className="proposal-edge-line"
                          style={{ left: `${ov.proposedEdgeFrame * pxPerFrame}px` }}
                        />
                      </div>
                    ))}
                  </div>
                );
              })}

              {/* Playhead */}
              <div className="playhead-line" style={{ left: `${frame * pxPerFrame}px` }}>
                <div className="playhead-cap" />
              </div>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
