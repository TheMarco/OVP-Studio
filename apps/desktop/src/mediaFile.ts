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
