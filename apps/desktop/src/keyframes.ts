type Keyframe = { generated?: boolean; at: number; value: number; toNext: 'hold' | 'linear' };

export function clipFrame(frame: number, clip: { start: number; length: number }): number {
  return Math.max(0, Math.min(clip.length - 1, Math.round(frame) - clip.start));
}

export function keyframes(value: unknown): Keyframe[] {
  const keys = (value as { keys?: unknown } | null)?.keys;
  return Array.isArray(keys) ? keys : [];
}

// Use the same half-open intervals as ovp_domain::sample_curve.
export function sampleCurve(keys: Keyframe[], frame: number): number | undefined {
  const next = keys.findIndex((key) => key.at > frame);
  if (next < 0) return keys.at(-1)?.value;
  if (next === 0) return keys[0].value;
  const a = keys[next - 1], b = keys[next];
  if (a.toNext === 'hold') return a.value;
  const t = (frame - a.at) / (b.at - a.at);
  return a.value * (1 - t) + b.value * t;
}

export function setKeyframe(keys: Keyframe[], at: number, value: number) {
  const i = keys.findIndex((key) => key.at >= at);
  const index = i < 0 ? keys.length : i;
  const replace = keys[index]?.at === at;
  const toNext = keys[replace ? index : index - 1]?.toNext ?? 'linear';
  const result = keys.slice();
  result.splice(index, replace ? 1 : 0, { at, value, toNext });
  return { keys: result };
}
