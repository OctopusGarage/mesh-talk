import { useState } from "react";

function emptyDraft() {
  return { text: "", images: [] as string[], request: "" };
}

// Keep the same submission key across view closes and uncertain replies.
// A later edit owns a new key, so an old acknowledgement cannot clear it.
export function useMomentDraft() {
  const [draft, setDraft] = useState(emptyDraft);
  function edit(patch: Partial<Pick<typeof draft, "text" | "images">>) {
    const request = crypto.randomUUID();
    setDraft((current) => ({ ...current, ...patch, request }));
  }
  return {
    ...draft,
    setText: (text: string) => edit({ text }),
    setImages: (images: string[]) => edit({ images }),
    onPublished: () =>
      setDraft((current) => (current === draft ? emptyDraft() : current)),
  };
}
