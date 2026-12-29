import { expect, it } from 'vitest';
import { importSummary, mediaMessage, suggestAssetId } from './mediaFile';

it('uses the file name on Windows and assigns a free ID to same-named takes', () => {
  const folder = 'C:\\Users\\Editor\\Videos\\Final selects\\';
  expect(suggestAssetId(folder + 'Take #01.mov', {})).toBe('a_Take_01');
  expect(suggestAssetId(folder + 'Take #02.mov', {})).toBe('a_Take_02');
  const assets = { a_Take_01: {}, a_Take_01_2: {} };
  expect(suggestAssetId('/Volumes/B/Take #01.mp4', assets)).toBe('a_Take_01_3');
  expect(suggestAssetId('/mnt/素材 🎥.mp4', { a_clip: {} })).toBe('a_clip_2');
  expect(suggestAssetId('v'.repeat(200) + '.mp4', {})).toMatch(/^[a-zA-Z][a-zA-Z0-9_-]{0,79}$/);
});

it('keeps actionable errors visible without dumping ffprobe diagnostics', () => {
  expect(mediaMessage('{"message":"Choose another ID."}')).toBe('Choose another ID.');
  expect(mediaMessage(new Error('Access denied'))).toBe('Access denied');
  expect(mediaMessage('{"message":"ffprobe error: internal details"}')).toContain('could not read');
});

it('preserves successes and file failures if the project refresh rejects', async () => {
  const summary = await importSummary(2, 'Draft', ['clip.mov · offline'], async () => { throw Error('Read failed'); });
  expect(summary.title).toBe('2 imported into Draft · 1 failed');
  expect(summary.warning).toContain('clip.mov · offline');
  expect(summary.warning).toContain('Read failed');
  expect(summary.warning).toContain('Reopen');
});
