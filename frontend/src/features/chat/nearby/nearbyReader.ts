// One summary fetch at a time leaves the second reader slot for the selected body.
export function createNearbyReader(
  snapshot: () => Promise<string[]>,
  refresh: (device: string) => Promise<void>,
  current: () => boolean,
  onError: (error: unknown) => void,
) {
  let known = new Set<string>();
  let pending: Promise<void> | undefined;
  let rosterChanged = false;
  async function reconcile(all: boolean) {
    do {
      rosterChanged = false;
      const peers = new Set(await snapshot());
      if (!current()) return;
      const wanted = [...peers].filter((device) => all || !known.has(device));
      known = peers;
      for (const device of wanted) {
        if (!current()) return;
        try {
          await refresh(device);
        } catch (error) {
          if (current()) onError(error);
        }
      }
      if (wanted.length && current()) await snapshot();
      all = false;
    } while (rosterChanged && current());
  }
  return {
    forget(device: string) {
      known.delete(device);
    },
    run(all: boolean) {
      if (!current()) return Promise.resolve();
      if (pending) {
        if (!all) rosterChanged = true;
        return pending;
      }
      pending = reconcile(all)
        .catch((error) => {
          if (current()) onError(error);
        })
        .finally(() => {
          pending = undefined;
        });
      return pending;
    },
  };
}
