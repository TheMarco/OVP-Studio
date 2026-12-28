import { afterEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { createOvpClient, createPreviewProject } from './api';
import { cutId, cutIssue, cutName, defaultFormat, displayRate, formatIssue, formatOperation } from './projectFormat';
import { projectInvoke } from './projectIPC';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it('keeps existing IDs and encodes display names exactly like macOS', () => {
  expect(cutName('main')).toBe('Original Cut');
  expect(cutId('alt_take-1')).toBe('alt_take-1');
  expect(cutId('Director’s Cut')).toBe('cut__Director_e2_80_99s-Cut');
  for (const name of ['Director’s Cut', 'A-B + C', '日本語', 'cut__literal', 'v2', '60 fps']) {
    expect(cutName(cutId(name))).toBe(name);
  }
  expect(cutName('cut__bad_zz')).toBe('cut__bad_zz');
  for (const name of ['Original cut', 'MAIN', 'a take', 'é'.repeat(13)]) {
    expect(cutIssue(name, ['main', cutId('A Take')])).not.toBe('');
  }
});

it('selects explicit conversion only for populated timelines and preserves the original', async () => {
  const vertical = { width: 1080, height: 1920, fps: { n: 30_000, d: 1001 } };
  const blank = createPreviewProject('Square', defaultFormat);
  expect(formatOperation(await blank.snapshot(), vertical).op).toBe('sequence.settings');
  expect(displayRate(defaultFormat.fps)).toBe('23.976 fps');
  expect(formatIssue({ ...vertical, width: 0 })).toMatch(/width/);

  const client = createOvpClient();
  const { project } = await client.openDemo(true);
  await client.branchCreate('alt');
  expect((await client.branchCompare('alt')).summary).toEqual([]);
  const change = formatOperation(project, vertical);
  expect(change.op).toBe('sequence.conform');
  await client.commit({
    apiVersion: project.schemaVersion, projectId: project.projectId, branchId: 'alt',
    baseRevision: project.revision, transactionId: 'vertical', description: 'Change settings',
    operations: [change],
  });
  expect(await client.snapshot('main')).toEqual(project);
  const alt = (await client.snapshot('alt')).sequences.main;
  expect(alt).toMatchObject(vertical);
  expect((await client.branchCompare('alt')).summary).toContain('Canvas · 1920 × 1080 → 1080 × 1920');
  expect(alt.clips.c1.length).toBe(180); // 144 frames at 24000/1001
  for (const [id, clip] of Object.entries(project.sequences.main.clips)) {
    if (alt.tracks[clip.trackId].kind === 'audio') expect(alt.clips[id]).toEqual(clip);
  }
  project.sequences.main.tracks.v1.locked = true;
  expect(formatIssue(vertical, project)).toMatch(/Unlock/);
});

it('binds both the client and delayed dialog commands to the session that opened them', async () => {
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  const delayed = projectInvoke(9);
  await createOvpClient(10).snapshot('main');
  await delayed('pairing_list_grants', { projectSession: 10 });
  expect(vi.mocked(invoke).mock.calls.map(([, args]) => args)).toEqual([
    { projectSession: 10, branch: 'main', revision: null },
    { projectSession: 9 },
  ]);
});
