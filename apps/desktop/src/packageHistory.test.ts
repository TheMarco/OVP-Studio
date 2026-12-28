import { afterEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { message } from '@tauri-apps/plugin-dialog';
import { choosePackageHistory, createOvpClient } from './api';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ message: vi.fn() }));

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

it.each([
  ['Cancel', []],
  ['Original Cut Only', ['project_open']],
  ['Restore History', ['project_package_history', 'project_open']],
] as const)('opening a transfer with %s preserves the requested history choice', async (choice, actions) => {
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  vi.mocked(invoke).mockResolvedValue(true);
  vi.mocked(message).mockResolvedValue(choice);
  const opened = await createOvpClient().openProject('Cut.ovp');
  expect(vi.mocked(invoke).mock.calls.map(call => call[0])).toEqual(['project_package_history', ...actions]);
  if (choice === 'Cancel') expect(opened).toBeNull();
  if (choice === 'Restore History') {
    expect(invoke).toHaveBeenCalledWith('project_package_history', { dir: 'Cut.ovp', restore: true });
  }
});

it('does not open a snapshot if the selected history disappears before restore', async () => {
  vi.stubGlobal('window', { __TAURI_INTERNALS__: {} });
  vi.mocked(invoke).mockResolvedValueOnce(true).mockResolvedValueOnce(false);
  vi.mocked(message).mockResolvedValue('Restore History');
  await expect(createOvpClient().openProject('Cut.ovp')).rejects.toThrow(/history/i);
  expect(invoke).not.toHaveBeenCalledWith('project_open', expect.anything());
});

it.each([
  ['Cancel', null],
  ['Ok', null],
  ['Original Cut Only', false],
  ['Include History', true],
  ['Yes', false],
  ['No', true],
] as const)('collecting a transfer with %s respects the sharing choice', async (choice, result) => {
  vi.mocked(message).mockResolvedValue(choice);
  expect(await choosePackageHistory('collect')).toBe(result);
  expect(message).toHaveBeenCalledWith(expect.stringContaining('alternate cuts'), expect.objectContaining({
    buttons: { yes: 'Original Cut Only', no: 'Include History', cancel: 'Cancel' },
  }));
});
