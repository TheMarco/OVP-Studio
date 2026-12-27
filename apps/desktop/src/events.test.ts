/// <reference types="vite/client" />
import { expect, it, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { createOvpClient } from './api';
import editorSource from '../src-tauri/src/lib.rs?raw';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

it('registers valid Tauri channels for every editor notification and releases them on close', async () => {
  const channels = new Set([...editorSource.matchAll(/\.emit\(\s*"([^"]+)"/g)].map(match => match[1]));
  const subscribed = new Set<string>();
  const stops = vi.fn();
  const received = vi.fn();
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  try {
    vi.mocked(listen).mockImplementation(async (topic, handler) => {
      expect(topic).toMatch(/^[a-zA-Z0-9_:/-]+$/);
      expect(channels.has(topic)).toBe(true);
      subscribed.add(topic);
      handler({ event: topic, id: 1, payload: 67 as never });
      return stops;
    });
    const dispose = await createOvpClient().onEvents(received);
    expect(subscribed).toEqual(new Set(['job-progress', 'job-completed', 'media-progress',
      'session-warning', 'project-changed', 'proposal-updated']));
    expect(received).toHaveBeenCalledWith('media-progress', 67);
    expect(channels).toEqual(new Set([...subscribed, 'preview-presented']));
    dispose();
    dispose();
    expect(stops).toHaveBeenCalledTimes(subscribed.size);
  } finally {
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  }
});
