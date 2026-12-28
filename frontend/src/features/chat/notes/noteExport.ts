import { strToU8, zipSync } from "fflate";
import type { Draft, Note } from "./notebook";

export function exportableNotes(versions: Note[]) {
  const counts = new Map<string, number>();
  for (const row of versions) counts.set(row.id, (counts.get(row.id) ?? 0) + 1);
  return versions.filter(
    (row) =>
      row.state === "active" && !row.protected && counts.get(row.id) === 1,
  );
}

function markdownName(title: string) {
  const clean = title.replace(/[^\p{L}\p{N} _-]/gu, "_").trim();
  return (Array.from(clean).slice(0, 80).join("") || "note") + ".md";
}

export function noteArchive(notes: Note[]) {
  const files: Record<string, Uint8Array> = {};
  notes.forEach(({ title, body }, i) => {
    // Numeric prefixes keep duplicate titles distinct on case-insensitive disks.
    files[String(i + 1).padStart(3, "0") + "-" + markdownName(title)] =
      strToU8(body);
  });
  // Stored entries bound CPU work even for a full notebook.
  return zipSync(files, { level: 0 });
}

function download(blob: Blob, name: string) {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob);
  a.download = name;
  try {
    a.click();
  } finally {
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
}
export function downloadNote(draft: Draft) {
  download(
    new Blob([draft.body], { type: "text/markdown;charset=utf-8" }),
    markdownName(draft.title),
  );
}
export function downloadArchive(notes: Note[]) {
  download(
    new Blob([noteArchive(notes)], { type: "application/zip" }),
    "notes.zip",
  );
}
