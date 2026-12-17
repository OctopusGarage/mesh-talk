import { DatabaseSync } from "node:sqlite";

export function openOfficeStorage(path, schedule = () => {}) {
  const db = new DatabaseSync(path);
  db.exec(
    "PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;CREATE TABLE IF NOT EXISTS alarm(due INTEGER)",
  );
  const storage = {
    sql: {
      exec(query, ...args) {
        if (!args.length && query.includes(";")) return db.exec(query);
        const values = args.map((value) =>
          value instanceof ArrayBuffer ? new Uint8Array(value) : value,
        );
        const rows = db.prepare(query).all(...values);
        return Object.assign(rows, {
          toArray: () => rows,
          one: () => {
            if (rows.length !== 1) throw Error("Expected one row");
            return rows[0];
          },
        });
      },
    },
    transactionSync(fn) {
      db.exec("BEGIN IMMEDIATE");
      try {
        const value = fn();
        db.exec("COMMIT");
        return value;
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
    },
    getAlarm: () => db.prepare("SELECT due FROM alarm").get()?.due ?? null,
    clearAlarm: () => db.exec("DELETE FROM alarm"),
    setAlarm(due) {
      storage.transactionSync(() => {
        storage.clearAlarm();
        db.prepare("INSERT INTO alarm VALUES(?)").run(due);
      });
      schedule();
    },
    close: () => db.close(),
  };
  return storage;
}
