// The recorder panel unmounts when the operator leaves Tools. Keep takes in
// the editor session, scoped to the original folder, project, cut and sequence.
type Position = { id: number; start: number; revision: number };
type Recording = Position & {
  wav: Uint8Array;
  submitted: boolean;
  assetId?: string;
  placing?: boolean;
  error?: string;
};
export type Take = Recording | (Position & { original: Blob });
export type PlaceTake = (wav: Uint8Array, start: number, assetId: string | undefined,
  rememberAsset: (id: string) => void) => Promise<void>;
type Listener = () => void;
export function createTakeShelf() {
  let next = 0;
  const rows = new Map<string, Take[]>();
  const empty: Take[] = [];
  const listeners = new Set<Listener>();
  function read(scope: string) { return rows.get(scope) ?? empty; }
  function update(scope: string, takes: Take[]) {
    if (takes.length) rows.set(scope, takes);
    else rows.delete(scope);
    for (const notify of listeners) notify();
  }
  return {
    read,
    subscribe(listener: Listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    keep(scope: string, wav: Uint8Array, start: number, revision: number) {
      const take = { id: ++next, wav, start, revision, submitted: false };
      update(scope, [...read(scope), take]);
      return take.id;
    },
    keepOriginal(scope: string, original: Blob, start: number, revision: number) {
      const take = { id: ++next, original, start, revision };
      update(scope, [...read(scope), take]);
      return take.id;
    },
    async submit(scope: string, id: number, place: PlaceTake) {
      // Read the live row here. A second panel may mount while the first
      // panel's import or commit is still in flight.
      const take = read(scope).find(t => t.id === id);
      if (!take || !('wav' in take) || take.submitted || take.placing) return;
      const patch = (fields: Partial<Recording>) => update(scope, read(scope).map(t =>
        t.id === id && 'wav' in t ? { ...t, ...fields } : t));
      patch({ placing: true, error: undefined });
      try {
        await place(take.wav, take.start, take.assetId, assetId => patch({ assetId }));
        patch({ placing: false, submitted: true });
      } catch (error) {
        patch({ placing: false, error: error instanceof Error ? error.message : String(error) });
      }
    },
    discard(scope: string, id: number) {
      update(scope, read(scope).filter(t => t.id !== id || ('wav' in t && t.placing)));
    }
  };
}
export const takeShelf = createTakeShelf();
