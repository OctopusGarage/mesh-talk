import { scheduleRefreshDeadline } from "./recoveryRefresh";

export class NativeReadUnavailable extends Error {}

/** UI read watchdog. Mutations must retain their acceptance/commit semantics.
 * Native work cannot be cancelled by a webview timeout: keep an explicit global
 * admission budget until the original operation settles, even after timeout. */
const MAX_PENDING_READS = 64;
let pending = 0;
export function readWithDeadline<T>(
  read: () => Promise<T>,
  timeoutMs = 10_000,
): Promise<T> {
  if (pending >= MAX_PENDING_READS)
    return Promise.reject(
      new NativeReadUnavailable("Native read capacity exhausted"),
    );
  pending++;
  let operation: Promise<T>;
  try {
    operation = Promise.resolve(read());
  } catch (error) {
    pending--;
    return Promise.reject(error);
  }
  return new Promise<T>((resolve, reject) => {
    const cancelDeadline = scheduleRefreshDeadline(timeoutMs, () =>
      reject(new NativeReadUnavailable("Native read timed out")),
    );
    operation.then(
      (value) => {
        pending--;
        cancelDeadline();
        resolve(value);
      },
      (error) => {
        pending--;
        cancelDeadline();
        reject(error);
      },
    );
  });
}

/** A serial or shared reader retains its key until the admitted operation drains. */
export function startTrackedRead<T>(request: () => Promise<T>) {
  let settled = Promise.resolve();
  const result = readWithDeadline(() => {
    const operation = request();
    settled = operation.then(
      () => {},
      () => {},
    );
    return operation;
  });
  return { result, settled };
}
