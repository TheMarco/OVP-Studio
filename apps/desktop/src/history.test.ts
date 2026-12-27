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
  await expect(client.historyStep(false, 4, 'private')).rejects.toThrow(/require main/);
  await expect(client.historyRestore(0, 4, 'private')).rejects.toThrow(/require main/);
  await expect(client.runRevert('run', 4, true, 'private')).rejects.toThrow(/require main/);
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
