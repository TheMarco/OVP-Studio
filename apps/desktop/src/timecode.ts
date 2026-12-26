import type { Clip, Sequence, WireRational } from './types';

export const AUDIO_RATE = 48_000;

/**
 * Exact half-to-even BigInt rounding matching `ovp-time::frame_sample` (`B(f)`):
 *   B(f) = round_half_even(f * 48000 * fps.den / fps.num)
 */
export function frameSample(frame: number, fps: WireRational): number {
  const num = BigInt(Math.trunc(frame)) * BigInt(AUDIO_RATE) * BigInt(fps.d);
  const den = BigInt(fps.n);
  if (den <= 0n) return 0;
  const neg = num < 0n;
  const absNum = neg ? -num : num;
  const q = absNum / den;
  const r = absNum % den;
  const twiceR = r * 2n;
  let rounded = q;
  if (twiceR > den || (twiceR === den && q % 2n !== 0n)) {
    rounded = q + 1n;
  }
  return Number(neg ? -rounded : rounded);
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

export function sequenceTotalFrames(seq: Sequence): number {
  let maxFrame = 1;
  for (const clip of Object.values(seq.clips)) {
    const tr = seq.tracks[clip.trackId];
    if (!tr) continue;
    const endFrame =
      tr.kind === 'audio'
        ? sampleToFrame(clip.start + clip.length, seq.fps)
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
