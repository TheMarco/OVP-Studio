export type DragHandle = {
  id: string;
  ready: Promise<void>;
  end: () => void;
};

// Pointer capture starts on press. Protect the edit only after the user
// crosses the same threshold that the timeline uses for moving a clip.
export class ClipDrag {
  private handle?: DragHandle;

  constructor(readonly pointerId: number, private originX: number, private begin: () => DragHandle) {}

  move(x: number) {
    const offset = x - this.originX;
    if (Math.abs(offset) < 3) return 0;
    this.handle ??= this.begin();
    return offset;
  }

  async finish(commit?: (transactionId: string) => Promise<void>) {
    const handle = this.handle;
    this.handle = undefined;
    if (!handle) return;
    try {
      // A fast drop can beat the native begin request.
      await handle.ready;
      await commit?.(handle.id);
    } finally {
      handle.end();
    }
  }
}
