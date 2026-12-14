// One instance per signed-in sidebar. A page can retire while its native
// upload still owns the single placement slot. Retain only the newest waiter.
export class DrivePlacement {
  private readonly attempts = new Map<string, number>();
  private sequence = 0;
  private running = false;
  private waiting?: () => void;
  constructor(private readonly uploading: (id?: string) => void) {}

  batch<T extends { id: string }>(entries: T[], status: Map<string, number>) {
    return entries
      .filter((e) => (status.get(e.id) ?? 2) < 2)
      .sort(
        (a, b) =>
          (this.attempts.get(a.id) ?? 0) - (this.attempts.get(b.id) ?? 0),
      )
      .slice(0, 4);
  }

  record(id: string) {
    this.uploading(id);
    this.attempts.delete(id);
    this.attempts.set(id, ++this.sequence);
    if (this.attempts.size > 128)
      this.attempts.delete(this.attempts.keys().next().value!);
  }

  schedule(task: () => Promise<void>) {
    const start = () => {
      this.running = true;
      void task().finally(() => {
        this.running = false;
        this.uploading();
        const next = this.waiting;
        this.waiting = undefined;
        next?.();
      });
    };
    if (this.running) this.waiting = start;
    else start();
    return () => {
      if (this.waiting === start) this.waiting = undefined;
    };
  }
}
