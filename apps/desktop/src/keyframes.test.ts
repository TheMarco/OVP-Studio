import { describe, expect, it } from 'vitest';
import { clipFrame, keyframes, sampleCurve, setKeyframe } from './keyframes';

describe('Keyframes in motion and shader controls', () => {
  const keys = keyframes({ keys: [
    { at: 2, value: 0.25, toNext: 'hold' },
    { at: 10, value: 0.75, toNext: 'linear' },
    { at: 20, value: 0.25, toNext: 'linear' },
  ] });

  it('shows the rendered value at the playhead, including the incoming key after a hold', () => {
    expect([0, 9, 10, 15, 20, 23].map((at) => sampleCurve(keys, at)))
      .toEqual([0.25, 0.25, 0.75, 0.5, 0.25, 0.25]);
    expect(sampleCurve(keyframes(0.2), 1)).toBeUndefined();
    expect(keyframes([1, 2])).toEqual([]);
  });

  it('inserts a key without changing the curve and retains interpolation when editing a key', () => {
    let edited = keys;
    for (const at of [15, 6, 2]) edited = setKeyframe(edited, at, sampleCurve(edited, at)!).keys;
    expect(edited.map((k) => k.at)).toEqual([2, 6, 10, 15, 20]);
    expect(keys).toHaveLength(3);
    for (let f = 0; f < 24; f++) expect(sampleCurve(edited, f)).toBeCloseTo(sampleCurve(keys, f)!);
    expect(setKeyframe(keys, 2, 0.1).keys[0]).toEqual({ at: 2, value: 0.1, toNext: 'hold' });
  });

  it('anchors only a manually edited easing sample', () => {
    const baked = keys.map(k => ({...k, generated:true}));
    const edited = setKeyframe(baked, 10, 0.8).keys;
    expect(edited.map(k=>k.generated)).toEqual([true,undefined,true]);
    expect(edited[1].value).toBe(0.8);
  });

  it('targets a real clip frame even when the playhead is outside the clip', () => {
    const shot = { start: 500, length: 24 };
    expect([480, 512, 524, 550].map((f) => clipFrame(f, shot))).toEqual([0, 12, 23, 23]);
  });
});
