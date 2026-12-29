import { expect,it } from 'vitest';
import { commandFor,parseLayout } from './shortcuts';

it('maps a swapped pair in the source viewer and preserves non-letter navigation',()=>{
  const keys=parseLayout({b:'k',k:'b'});
  expect(commandFor('B',keys)).toBe('k');
  expect(commandFor('k',keys)).toBe('b');
  expect(commandFor('ArrowLeft',keys)).toBe('ArrowLeft');
  expect(commandFor('b',{b:'x'})).toBe('');
});
it('rejects conflicts including portable Mac tool keys',()=>{
  for(const layout of [{j:'k'},{m:'t'},{m:'?'},{x:'y'},[],null]) expect(()=>parseLayout(layout)).toThrow();
});
