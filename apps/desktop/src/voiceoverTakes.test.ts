import { expect, it } from 'vitest';
import { createTakeShelf } from './voiceoverTakes';

it('keeps finished and late WAVs when leaving Tools and isolates alternate cuts', async () => {
  const shelf = createTakeShelf();
  let notifications = 0;
  const leave = shelf.subscribe(() => notifications++);
  const wav = new Uint8Array([17, 22]);
  const id = shelf.keep('project/main', wav, 42, 5);
  leave();
  const other = shelf.keep('project/main', wav, 66, 6);
  expect(notifications).toBe(1);
  expect(shelf.read('project/alternate')).toEqual([]);
  expect(shelf.read('other/main')).toEqual([]);
  expect(shelf.read('project/main')[0]).toEqual({id, wav, start:42, revision:5, submitted:false});
  await shelf.submit('project/main', id, async () => {});
  shelf.discard('project/main', other);
  expect(shelf.read('project/main')).toMatchObject([{id, submitted:true}]);
});

it('keeps undecodable recorder bytes on the original cut until discarded', async () => {
  const shelf = createTakeShelf();
  const audio = new Blob([new Uint8Array([0, 255, 87, 62])], {type:'audio/ogg'});
  const id = shelf.keepOriginal('project/cut', audio, 18, 7);
  await shelf.submit('project/cut', id, async () => { throw Error('Unexpected placement'); });
  expect(shelf.read('project/main')).toEqual([]);
  const [take] = shelf.read('project/cut');
  if (!('original' in take)) throw Error('Raw take was lost');
  expect(take.start).toBe(18);
  expect(take.revision).toBe(7);
  expect(take.original.type).toBe('audio/ogg');
  expect([...new Uint8Array(await take.original.arrayBuffer())]).toEqual([0, 255, 87, 62]);
  shelf.discard('project/cut', id);
  expect(shelf.read('project/cut')).toEqual([]);
});

it('protects a pending placement from a remount, repeated clicks and discard', async () => {
  const shelf = createTakeShelf();
  const id = shelf.keep('cut', new Uint8Array([8]), 31, 7);
  let finish!: () => void;
  const pending = new Promise<void>(resolve => { finish = resolve; });
  let calls = 0;
  const use = () => shelf.submit('cut', id, async (_wav, _frame, _old, imported) => {
    calls++;
    imported('mic');
    await pending;
  });
  const first = use();
  shelf.discard('cut', id);
  await use();
  expect(shelf.read('cut')).toMatchObject([{id, assetId:'mic', placing:true, submitted:false}]);
  finish();
  await first;
  await use();
  expect(calls).toBe(1);
  expect(shelf.read('cut')).toMatchObject([{id, placing:false, submitted:true}]);
});
