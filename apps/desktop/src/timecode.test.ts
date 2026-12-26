import { describe, expect, it } from 'vitest';
import { formatSmpte, frameSample } from './timecode';

describe('OVP exact rational timecode and B(f)', () => {
  it('matches V4 specification exact sample vectors', () => {
    expect(frameSample(5, { n: 30000, d: 1001 })).toBe(8008);
    expect(frameSample(96, { n: 24000, d: 1001 })).toBe(192192);
    expect(frameSample(-10, { n: 24000, d: 1001 })).toBe(-20020);
  });

  it('formats tabular SMPTE timecodes cleanly', () => {
    expect(formatSmpte(0, { n: 24000, d: 1001 })).toBe('00:00:00:00');
    expect(formatSmpte(144, { n: 24000, d: 1001 })).toBe('00:00:06:00');
    expect(formatSmpte(240, { n: 24000, d: 1001 })).toBe('00:00:10:00');
  });
});
