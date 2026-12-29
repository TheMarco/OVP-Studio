import { expect, it } from 'vitest';
import { createOvpClient } from './api';
import { frameSample } from './timecode';

it('steps one edit at a time, rejects a stale request, and clears redo on a new branch of history', async () => {
  const client = createOvpClient();
  const { project } = await client.openDemo(true);
  const rename = (baseRevision: number, name: string) => client.commit({
    apiVersion: project.schemaVersion, projectId: project.projectId, branchId: 'main',
    baseRevision, transactionId: 'edit_' + baseRevision, description: 'Rename shot',
    operations: [{ op: 'clip.rename', sequenceId: 'main', clipId: 'c1', name }],
  });
  for (let i = 0; i < 4; i++) await rename(i, 'cut ' + (i + 1));
  expect((await client.historyList('main', 2)).map(r => r.revision)).toEqual([3, 4]);
  await expect(client.historyStep(false, 4, 'private')).rejects.toThrow(/Unknown cut/);
  await expect(client.historyRestore(0, 4, 'private')).rejects.toThrow(/require the Original Cut/);
  await expect(client.runRevert('run', 4, true, 'private')).rejects.toThrow(/require the Original Cut/);
  await expect(client.historyStep(false, 0, 'main')).rejects.toThrow(/REVISION_CONFLICT/);
  for (const [redo, rev, n] of [[false, 4, 3], [false, 5, 2], [true, 6, 3], [true, 7, 4], [false, 8, 3]] as const) {
    await client.historyStep(redo, rev, 'main');
    expect((await client.snapshot()).sequences.main.clips.c1.name).toBe('cut ' + n);
  }
  await rename(9, 'new');
  await expect(client.historyStep(true, 10, 'main')).rejects.toThrow(/Nothing to redo/);
});

it('submits linked picture and sound in one move using frame and sample units', async () => {
  const client = createOvpClient();
  const { project } = await client.openDemo(true);
  const seq = project.sequences.main;
  const [soundId, sound] = Object.entries(seq.clips).find(([, c]) => c.linkGroup === seq.clips.c3.linkGroup && c.trackId === 'a1')!;
  const start = seq.clips.c3.start;
  const { transaction } = await client.compileEdit('main', project.revision, 'move', {
    kind: 'move.linked', sequenceId: 'main', clipId: 'c3', toStartFrame: start + 7,
  });
  expect(transaction.operations).toHaveLength(2);
  await client.commit(transaction);
  const clips = (await client.snapshot()).sequences.main.clips;
  expect(clips.c3.start).toBe(start + 7);
  expect(clips[soundId].start - sound.start).toBe(frameSample(start + 7, seq.fps) - frameSample(start, seq.fps));
});

it('keeps picture and sound independent on either side of a linked split', async () => {
  const client = createOvpClient();
  await client.openDemo(true);
  const split = { kind: 'split.linked', sequenceId: 'main', clipId: 'c1', atFrame: 48,
    rightIds: { c1: 'vr', a_c1: 'ar' } };
  const invalid = await client.compileEdit('main', 0, 'bad', { ...split, rightIds: { c1: 'vr', a_c1: 'c2' } });
  await expect(client.commit(invalid.transaction)).rejects.toThrow(/split ID/);
  expect((await client.snapshot()).revision).toBe(0);
  await client.commit((await client.compileEdit('main', 0, 'razor', split)).transaction);
  const clips = (await client.snapshot()).sequences.main.clips;
  expect(clips.c1.linkGroup).toBe(clips.a_c1.linkGroup);
  expect(clips.vr.linkGroup).toBeTruthy();
  expect(clips.vr.linkGroup).toBe(clips.ar.linkGroup);
  expect(clips.vr.linkGroup).not.toBe(clips.c1.linkGroup);
  expect(clips.vr.sourceIn).toEqual({ n: 3003, d: 1000 });
  expect(clips.ar.sourceIn).toEqual({ n: 1001, d: 500 });
  expect(clips.a_c1.fades).toEqual({ head: 480 });
  expect(clips.ar.fades).toEqual({ tail: 480 });

  const remove = await client.compileEdit('main', 1, 'delete_pair', {
    kind: 'remove.linked', sequenceId: 'main', clipId: 'vr', mode: 'ripple',
  });
  await client.commit(remove.transaction);
  const remaining = (await client.snapshot()).sequences.main.clips;
  expect(remaining.vr).toBeUndefined();
  expect(remaining.ar).toBeUndefined();
  expect(remaining.c1).toEqual(clips.c1);
  expect(remaining.a_c1).toEqual(clips.a_c1);
  expect(remaining.c2.start).toBe(48);
  expect(remaining.a_c2.start).toBe(96096);
  await client.historyStep(false, 2, 'main');
  expect((await client.snapshot()).sequences.main.clips).toEqual(clips);
});

it('adds a private take to the selected cut without changing the main bin or history', async () => {
  const client = createOvpClient();
  const { project } = await client.openDemo(true);
  await client.branchCreate('rough_cut');
  const { receipt } = await client.mediaImport('Card B/Interview.mov', 'alternate', true, 'rough_cut');
  expect(receipt.branchId).toBe('rough_cut');
  expect((await client.snapshot('rough_cut')).assets.alternate.name).toBe('Interview.mov');
  expect(await client.snapshot('main')).toEqual(project);
  expect(await client.historyList('main')).toEqual([]);
});

it('keeps alternate undo isolated and excludes undone edits from merge', async () => {
  const client = createOvpClient();
  const { project } = await client.openDemo(true);
  await client.branchCreate('portrait', 'main');
  await client.commit({
    apiVersion: project.schemaVersion, projectId: project.projectId, branchId: 'portrait',
    baseRevision: 0, transactionId: 'portrait_rename', description: 'Rename',
    operations: [{ op: 'clip.rename', sequenceId: 'main', clipId: 'c1', name:'New' }],
  });
  await client.historyStep(false, 1, 'portrait');
  await expect(client.historyStep(false, 2, 'portrait')).rejects.toThrow(/Nothing to undo/);
  await expect(client.branchStageMerge('portrait', 'merge')).rejects.toThrow(/no edits/);
  await client.historyStep(true, 2, 'portrait');
  expect((await client.snapshot()).revision).toBe(0);
  await client.branchStageMerge('portrait','merge');
});
