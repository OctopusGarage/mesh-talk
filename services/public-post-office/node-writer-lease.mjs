import { DatabaseSync } from "node:sqlite";

// A dedicated SQLite transaction reserves the writer without storing mail,
// credentials or cursor data in the control file.
export function acquireWriterLease(file, owner) {
  let lease;
  try {
    lease = new DatabaseSync(file);
    lease.exec("BEGIN IMMEDIATE");
    return lease;
  } catch {
    lease?.close();
    throw Error("Could not acquire the " + owner + " writer lock");
  }
}
