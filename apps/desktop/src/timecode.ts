import type { Clip, Sequence, WireRational } from './types';

export const AUDIO_RATE = 48_000;

/** Match sequence.conform. Use the nearest frame and round ties forward. */
export function conformFrame(at: number, from: WireRational, to: WireRational): number {
  const n = BigInt(at) * BigInt(to.n) * BigInt(from.d);
  const d = BigInt(from.n) * BigInt(to.d);
  const remainder = (n % d + d) % d;
  const frame = (n - remainder) / d + (2n * remainder >= d ? 1n : 0n);
  return Math.min(Number.MAX_SAFE_INTEGER, Math.max(Number.MIN_SAFE_INTEGER, Number(frame)));
}

/** B(f) = floor(f * 48000 * fps.d / fps.n), including negative frames. */
export function frameSample(frame: number, fps: WireRational): number {
  if (fps.n <= 0 || fps.d <= 0) return 0;
  const num = BigInt(Math.trunc(frame)) * BigInt(AUDIO_RATE) * BigInt(fps.d);
  const den = BigInt(fps.n);
  return Number(num / den - (num % den < 0n ? 1n : 0n));
}

export function sampleToFrame(sample: number, fps: WireRational): number {
  const f = (sample * fps.n) / (AUDIO_RATE * fps.d);
  return Math.round(f);
}

export function fpsFloat(fps: WireRational): number {
  return fps.n / fps.d;
}

export function formatSmpte(frame: number, fps: WireRational): string {
  const nominal = Math.max(1, Math.round(fps.n / fps.d));
  const safe = Math.max(0, Math.trunc(frame));
  const ff = safe % nominal;
  const totalSec = Math.floor(safe / nominal);
  const ss = totalSec % 60;
  const totalMin = Math.floor(totalSec / 60);
  const mm = totalMin % 60;
  const hh = Math.floor(totalMin / 60);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(hh)}:${pad(mm)}:${pad(ss)}:${pad(ff)}`;
}

// Include the last partial picture frame for playback and export. Timeline
// handles continue to snap to the nearest picture frame in clipFrameBounds.
export function audioEndFrame(endSample: number, fps: WireRational): number {
  if (endSample <= 0 || fps.n <= 0 || fps.d <= 0) return 0;
  const den = BigInt(AUDIO_RATE) * BigInt(fps.d);
  return Number((BigInt(endSample) * BigInt(fps.n) + den - 1n) / den);
}

export function sequenceTotalFrames(seq: Sequence): number {
  let maxFrame = 1;
  for (const clip of Object.values(seq.clips)) {
    const tr = seq.tracks[clip.trackId];
    if (!tr) continue;
    const endFrame =
      tr.kind === 'audio'
        ? audioEndFrame(clip.start + clip.length, seq.fps)
        : clip.start + clip.length;
    if (endFrame > maxFrame) maxFrame = endFrame;
  }
  return maxFrame;
}

export function clipFrameBounds(clip: Clip, seq: Sequence): { startFrame: number; endFrame: number } {
  const tr = seq.tracks[clip.trackId];
  if (tr?.kind === 'audio') {
    return {
      startFrame: sampleToFrame(clip.start, seq.fps),
      endFrame: sampleToFrame(clip.start + clip.length, seq.fps),
    };
  }
  return {
    startFrame: clip.start,
    endFrame: clip.start + clip.length,
  };
}

export function formatRationalSeconds(r: WireRational): string {
  const sec = r.n / r.d;
  return `${sec.toFixed(3)}s (${r.n}/${r.d})`;
}
