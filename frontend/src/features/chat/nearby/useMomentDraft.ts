import type { RefreshCursor } from "./momentRefresh";
import { useRef, useState } from "react";

export type Publication =
  "alreadyPublished" | "published" | "changed" | "full" | "publishFailed";
interface Draft {
  text: string;
  images: string[];
  request: string;
  result?: Publication;
  reviewed?: string;
}
function emptyDraft(): Draft {
  return { text: "", images: [], request: "" };
}

// The session owns the outcome even when the editor has been unmounted.
// A later edit has its own request and cannot consume the old acknowledgement.
export function useMomentDraft() {
  const editorPosition = useRef<{
    request: string;
    start: number;
    end: number;
    top: number;
    direction: HTMLTextAreaElement["selectionDirection"];
  } | null>(null);
  const refreshCursor = useRef<RefreshCursor>({ current: "" });
  const [draft, setDraft] = useState(emptyDraft);
  const [interruptedImage, setInterruptedImage] = useState<{
    name: string;
    invalid: boolean;
  } | null>(null);
  const [pendingWrite, setPendingWrite] = useState(false);
  const [deleted, setDeleted] = useState(false);
  const [failedDeletes, setFailedDeletes] = useState<string[]>([]);
  function recordDeletion(id: string, failed: boolean) {
    setFailedDeletes((ids) => {
      const others = ids.filter((item) => item !== id);
      // Keep at most one failure per original in the local 64-post library.
      return failed ? [...others.slice(-63), id] : others;
    });
  }
  function edit(patch: Partial<Pick<Draft, "text" | "images">>) {
    const request = crypto.randomUUID();
    setDraft((current) => ({
      ...current,
      ...patch,
      request,
      result: undefined,
    }));
  }
  return {
    ...draft,
    editorPosition,
    refreshCursor,
    interruptedImage,
    setInterruptedImage,
    pendingWrite,
    setPendingWrite,
    deleted,
    setDeleted,
    failedDeletes,
    recordDeletion,
    review: (audience: string) =>
      setDraft((current) => ({ ...current, reviewed: audience })),
    setText: (text: string) => edit({ text }),
    setImages: (images: string[]) => edit({ images }),
    settle: (result: Publication) =>
      setDraft((current) => {
        if (current.request !== draft.request || !draft.request) return current;
        return {
          ...(result === "published" || result === "alreadyPublished"
            ? emptyDraft()
            : current),
          result,
        };
      }),
    consume: () =>
      setDraft((current) =>
        current === draft ? { ...current, result: undefined } : current,
      ),
  };
}
