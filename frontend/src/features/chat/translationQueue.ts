export function eligibleText(text: string) {
  return (
    text.length <= 8000 &&
    [...text].length <= 4000 &&
    !text.includes("\0") &&
    /\p{L}/u.test(text) &&
    !/^(?:https?:\/\/|www\.)\S+$/i.test(text.trim())
  );
}

// One native session at a time across conversation changes. Unmounting a row
// removes its pending work without releasing a running native session early.
export class TranslationQueue {
  private pending = new Set<() => Promise<void>>();
  private busy = false;
  add(task: () => Promise<void>) {
    this.pending.add(task);
    this.next();
    return () => {
      this.pending.delete(task);
    };
  }
  private next() {
    if (this.busy) return;
    const task = this.pending.values().next().value;
    if (!task) return;
    this.pending.delete(task);
    this.busy = true;
    void task().finally(() => {
      this.busy = false;
      this.next();
    });
  }
}
