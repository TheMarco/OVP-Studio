import { it, expect } from 'vitest';
import { passageRange } from './components/CaptionsPanel';

it('converts cue field strings to an ordered numeric preview range', () => {
  expect(passageRange('9', '100')).toEqual({action:'extractRange', start:9, end:100, previewEdit:true});
  expect(passageRange('0', '1')?.start).toBe(0);
  for (const [a,b] of [['','4'],['2',''],['2','2'],['10','9'],['-1','2'],['1','2.5'],['0','1e20']]) {
    expect(passageRange(a,b)).toBeNull();
  }
});
