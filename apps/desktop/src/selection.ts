import type { Sequence } from './types';
import { audioEndFrame, clipFrameBounds, frameSample } from './timecode';

export function groupEdit(seq: Sequence, selection: string[], op: Record<string, unknown>): Record<string, unknown>[] {
  const selected = new Set(selection.filter(id => seq.clips[id]));
  const primary = String(op.clipId);
  if (selected.size < 2 || !selected.has(primary)) return [op];
  if (op.op === 'effect.param') {
    const effect = seq.clips[primary].effects[String(op.effectId)];
    const ordinal = seq.clips[primary].effectOrder.filter(id => seq.clips[primary].effects[id].type === effect.type)
      .indexOf(String(op.effectId));
    return [...selected].flatMap(clipId => {
      const clip = seq.clips[clipId];
      const effectId = clip.effectOrder.filter(id => clip.effects[id].type === effect.type)[ordinal];
      return effectId ? [{ ...op, clipId, effectId }] : [];
    });
  }
  if (!['clip.move', 'clip.trim', 'clip.remove'].includes(String(op.op))) return [op];
  const links = new Set([...selected].map(id => seq.clips[id].linkGroup).filter(Boolean));
  for (const [id, clip] of Object.entries(seq.clips)) if (clip.linkGroup && links.has(clip.linkGroup)) selected.add(id);
  const rows = [...selected].map(id => ({ id, clip:seq.clips[id], ...clipFrameBounds(seq.clips[id],seq) }));
  if (rows.some(({clip}) => seq.tracks[clip.trackId].locked)) throw new Error('Selection includes a locked track.');
  const frames = Number(op.deltaFrames ?? 0);
  // Match the picture edge used by move.linked/trim.linked. Preserve any mic offset.
  const anchors = new Map<string, { startFrame: number; endFrame: number }>();
  for (const row of rows) {
    const group = row.clip.linkGroup;
    if (group && seq.tracks[row.clip.trackId].kind === 'video' && (row.id === primary || !anchors.has(group))) {
      anchors.set(group, row);
    }
  }
  let change = frames;
  for (const row of rows) {
    const audio = seq.tracks[row.clip.trackId].kind === 'audio';
    const picture = audio && row.clip.linkGroup && anchors.get(row.clip.linkGroup);
    if (picture) {
      row.startFrame = picture.startFrame;
      row.endFrame = picture.endFrame;
    }
    if (op.op === 'clip.move') {
      const earliest = audio ? audioEndFrame(frameSample(row.startFrame, seq.fps) - row.clip.start, seq.fps) : 0;
      change = Math.max(change, earliest - row.startFrame);
    }
  }
  return rows.sort((a,b) => (op.op === 'clip.move' && change < 0 ? 1 : -1)*(a.startFrame-b.startFrame))
    .map(({id,clip,startFrame,endFrame}) => {
      const edge = op.edge === 'tail' ? endFrame : startFrame;
      const delta = seq.tracks[clip.trackId].kind === 'audio'
        ? frameSample(edge+change,seq.fps)-frameSample(edge,seq.fps) : change;
      const base = { op:op.op, sequenceId:op.sequenceId, clipId:id };
      if (op.op === 'clip.move') return { ...base, trackId:clip.trackId, start:clip.start+delta };
      if (op.op === 'clip.trim') return { ...base, edge:op.edge, mode:op.mode, delta };
      return { ...base, mode:op.mode };
    });
}
