/// <reference types="vite/client" />
import { expect, it, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { createOvpClient } from './api';
import editorSource from '../src-tauri/src/lib.rs?raw';
import projectSource from '../src-tauri/src/projects.rs?raw';

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

it('registers valid Tauri channels for every editor notification and releases them on close', async () => {
  const channels = new Set([...(editorSource + projectSource).matchAll(/\.emit\(\s*"([^"]+)"/g)].map(match => match[1]));
  const subscribed = new Set<string>();
  const stops = vi.fn();
  const received = vi.fn();
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  try {
    vi.mocked(listen).mockImplementation(async (topic, handler) => {
      expect(topic).toMatch(/^[a-zA-Z0-9_:/-]+$/);
      expect(channels.has(topic)).toBe(true);
      subscribed.add(topic);
      for (const projectSession of [4,5]) {
        handler({ event: topic, id: 1, payload: {projectSession,percent:67,message:'Save warning'} as never });
      }
      return stops;
    });
    const dispose = await createOvpClient(5).onEvents(received);
    expect(subscribed).toEqual(new Set(['job-progress', 'job-completed', 'media-progress',
      'session-warning', 'project-changed', 'proposal-updated']));
    expect(received).toHaveBeenCalledWith('media-progress', 67);
    expect(received).toHaveBeenCalledWith('session-warning', 'Save warning');
    expect(received).toHaveBeenCalledTimes(subscribed.size);
    expect(received).toHaveBeenCalledWith('project-changed', expect.objectContaining({projectSession:5}));
    expect(channels).toEqual(new Set([...subscribed, 'preview-presented']));
    dispose();
    dispose();
    expect(stops).toHaveBeenCalledTimes(subscribed.size);
  } finally {
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  }
});
