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
  private pending = new Map<() => Promise<void>, boolean>();
  private busy = false;
  add(task: () => Promise<void>, priority = false) {
    this.pending.set(task, priority);
    this.next();
    return () => {
      this.pending.delete(task);
    };
  }
  private next() {
    if (this.busy) return;
    // Explicit actions first, then the newest visible messages.
    let task: (() => Promise<void>) | undefined;
    for (const [candidate, priority] of this.pending) {
      task = candidate;
      if (priority) break;
    }
    if (!task) return;
    this.pending.delete(task);
    this.busy = true;
    void task().finally(() => {
      this.busy = false;
      this.next();
    });
  }
}

export function languageName(code: string, locale: string) {
  try {
    return (
      new Intl.DisplayNames([locale], { type: "language" }).of(
        code === "zh" ? "zh-Hans" : code,
      ) ?? code
    );
  } catch {
    return code;
  }
}
