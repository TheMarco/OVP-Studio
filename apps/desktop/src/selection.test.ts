import { expect, it } from 'vitest';
import { createOvpClient } from './api';
import { frameSample, clipFrameBounds } from './timecode';
import { groupEdit } from './selection';

it('moves linked partners once and converts audio at the original frame boundary', async () => {
  const { project } = await createOvpClient().openDemo(true);
  const seq = project.sequences.main;
  seq.fps = {n:30000,d:1001};
  const [soundId,sound] = Object.entries(seq.clips).find(([,c]) =>
    c.linkGroup === seq.clips.c3.linkGroup && c.trackId === 'a1')!;
  const f = clipFrameBounds(seq.clips.c3, seq).startFrame;
  sound.start = frameSample(f + 1, seq.fps) + 337;
  const selected = ['c3','c1',soundId];
  const edit = { op:'clip.move', sequenceId:'main', clipId:'c3', deltaFrames:3 };
  const tx = groupEdit(seq,selected,edit);
  expect(new Set(tx.map(row => row.clipId)).size).toBe(tx.length);
  expect(tx.length).toBeGreaterThanOrEqual(4);
  expect(tx.find(op => op.clipId === soundId)).toMatchObject({
    start:sound.start + frameSample(f+3,seq.fps)-frameSample(f,seq.fps),
  });
  seq.tracks.a1.locked = true;
  expect(() => groupEdit(seq,selected,edit)).toThrow(/locked/);
});

it('matches effect instances across selection without changing other clips', async () => {
  const {project} = await createOvpClient().openDemo(true);
  const seq=project.sequences.main;
  for (const id of ['c1','c3']) {
    const clip=seq.clips[id];
    const key='fx_'+id;
    clip.effectOrder=[key];
    clip.effects[key]={ type:'core.exposure', params:{stops:id==='c1'?1:2}, enabled:true, version:'1.0.0' };
  }
  const ops=groupEdit(seq,['c1','c3'],{ op:'effect.param', clipId:'c1', effectId:'fx_c1', param:'stops', value:0 });
  expect(ops.map(op=>op.effectId)).toEqual(['fx_c1','fx_c3']);
  expect(ops.every(op=>op.value===0)).toBe(true);
});
