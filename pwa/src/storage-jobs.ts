import { onRetire } from "./device.js";
import { encode, type Task } from "./storage-codec.js";
let worker: Worker | undefined,
  retired = false,
  unsupported = false;
let tail = Promise.resolve();
let rejectJob: (() => void) | undefined;
onRetire(() => {
  retired = true;
  worker?.terminate();
  worker = undefined;
  rejectJob?.();
});
// One in-flight clone at a time. Leave small outbox and receipt operations
// independent of large directory refreshes.
export function processRecord(task: Task) {
  const run = tail.then(async () => {
    if (retired) throw Error("Locked");
    if (unsupported || typeof Worker === "undefined") return encode(task);
    try {
      worker ??= new Worker(new URL("./storage-worker.js", import.meta.url), {
        type: "module",
      });
      const current = worker;
      const reply = await new Promise<{ value?: unknown; failed?: boolean }>(
        (resolve, reject) => {
          rejectJob = () => reject(Error("Storage worker unavailable"));
          current.onmessage = (event) => resolve(event.data);
          current.onerror = current.onmessageerror = rejectJob;
          current.postMessage(task);
        },
      ).finally(() => {
        rejectJob = undefined;
        current.onmessage = current.onerror = current.onmessageerror = null;
      });
      if (reply.failed)
        throw new DOMException("Invalid encrypted record", "DataError");
      return reply.value;
    } catch (e) {
      if (retired || (e instanceof DOMException && e.name === "DataError"))
        throw e;
      worker?.terminate();
      worker = undefined;
      unsupported = true;
      return encode(task);
    }
  });
  tail = run.then(
    () => {},
    () => {},
  );
  return run;
}
