import { expect, it, vi } from 'vitest';
import { ClipDrag } from './clipDrag';

it('keeps 130 selections and small pointer movements out of the live event window', async () => {
  const begin = vi.fn();
  const commit = vi.fn();
  for (let i = 0; i < 130; i++) {
    const pointer = new ClipDrag(i, 100, begin);
    if (i % 2) expect(pointer.move(102)).toBe(0);
    await pointer.finish(commit);
  }
  expect(begin).not.toHaveBeenCalled();
  expect(commit).not.toHaveBeenCalled();
});

it('registers once and commits a fast drop with the reserved transaction before releasing', async () => {
  const calls: string[] = [];
  let started!: () => void;
  const ready = new Promise<void>(resolve => { started = resolve; });
  const begin = vi.fn(() => ({id: 'drag_1', ready, end: () => calls.push('end')}));
  const pointer = new ClipDrag(1, 100, begin);
  expect(pointer.move(97)).toBe(-3);
  expect(pointer.move(115)).toBe(15);
  const drop = pointer.finish(async id => { calls.push(id); });
  await pointer.finish(); // Lost capture after pointer-up.
  expect(calls).toEqual([]);
  started();
  await drop;
  expect(begin).toHaveBeenCalledOnce();
  expect(calls).toEqual(['drag_1', 'end']);
});
