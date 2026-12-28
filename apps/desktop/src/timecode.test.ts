import { describe, expect, it } from 'vitest';
import { audioEndFrame, conformFrame, formatSmpte, frameSample } from './timecode';

it('maps playheads and marks across rate changes, including exact half frames', () => {
  const old = { n: 24_000, d: 1001 };
  const next = { n: 30_000, d: 1001 };
  expect(conformFrame(48, old, next)).toBe(60);
  expect(conformFrame(60, next, old)).toBe(48);
  expect(conformFrame(10, old, next)).toBe(13);
  expect(conformFrame(-10, old, next)).toBe(-12);
});

describe('OVP exact rational timecode and B(f)', () => {
  it('matches V4 specification exact sample vectors', () => {
    const ntsc = { n: 30000, d: 1001 };
    expect([-2, -1, 0, 1, 2, 3, 4, 5].map(f => frameSample(f, ntsc)))
      .toEqual([-3204, -1602, 0, 1601, 3203, 4804, 6406, 8008]);
    expect(frameSample(1, { n: 60000, d: 1001 })).toBe(800);
    expect(audioEndFrame(3203, ntsc)).toBe(2);
    expect(audioEndFrame(3204, ntsc)).toBe(3);
    expect(frameSample(2 ** 40, ntsc)).toBe(Number((2n ** 40n) * 8008n / 5n));
    expect(frameSample(96, { n: 24000, d: 1001 })).toBe(192192);
    expect(frameSample(-10, { n: 24000, d: 1001 })).toBe(-20020);
  });

  it('formats tabular SMPTE timecodes cleanly', () => {
    expect(formatSmpte(0, { n: 24000, d: 1001 })).toBe('00:00:00:00');
    expect(formatSmpte(144, { n: 24000, d: 1001 })).toBe('00:00:06:00');
    expect(formatSmpte(240, { n: 24000, d: 1001 })).toBe('00:00:10:00');
  });
});
