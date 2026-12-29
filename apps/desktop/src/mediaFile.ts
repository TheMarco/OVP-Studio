// The leaf can contain either separator when a path is pasted into the dialog.
export function suggestAssetId(path: string, existing: Readonly<Record<string, unknown>>): string {
  const name = path.trim().split(/[\\/]/).at(-1) ?? '';
  const stem = name.replace(/\.[^.]*$/, '').replace(/[^a-zA-Z0-9_-]+/g, '_').replace(/^_+|_+$/g, '');
  const base = 'a_' + (stem || 'clip').slice(0, 64);
  let id = base;
  for (let n = 2; Object.hasOwn(existing, id); n++) id = base + '_' + n;
  return id;
}

export function mediaMessage(error: unknown): string {
  let detail = error;
  if (typeof detail === 'string') {
    try { detail = JSON.parse(detail); } catch { return String(error); }
  }
  if (detail && typeof detail === 'object' && 'message' in detail) {
    const message = String(detail.message);
    if (message.startsWith('ffprobe error:')) {
      return 'Studio could not read this file. Check that the file is complete and uses a supported media format.';
    }
    return message;
  }
  return String(error);
}

// Import has committed by this point. Keep its result independent of the
// follow-up read, so retrying a refresh never re-imports successful files.
export async function importSummary(count: number, cut: string, errors: string[], refresh: () => Promise<unknown>) {
  const details = [...errors];
  try { await refresh(); }
  catch (error) { details.push('Could not refresh the project. Reopen it to see the imported files. ' + mediaMessage(error)); }
  const title = count + ' imported into ' + cut + (errors.length ? ' · ' + errors.length + ' failed' : '');
  return { title, warning: details.join('\n') };
}
