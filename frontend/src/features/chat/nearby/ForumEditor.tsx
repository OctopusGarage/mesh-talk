import { useRef, useEffect, useLayoutEffect, type FormEvent } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { nearbyApi } from "@/lib/api/nearby";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { maxImages, prepareForumImage, type ForumImage } from "./forumContent";

export interface ForumDraft {
  text: string;
  images: ForumImage[];
  markdown: boolean;
  id: string;
  revision: number;
}

export function ForumEditor({
  draft,
  api,
  disabled,
  onChange,
  onBusy,
  onError,
}: {
  draft: ForumDraft;
  api: ReturnType<typeof nearbyApi>;
  disabled: boolean;
  onChange: (draft: ForumDraft) => void;
  onBusy: (busy: boolean) => void;
  onError: (error: string) => void;
}) {
  const { t } = useTranslation();
  const input = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const working = useRef(false);
  const add = async (files: (File | string)[]) => {
    const field = input.current;
    if (!field || disabled || working.current || !files.length) return;
    const existing = draft.images.filter((i) =>
      draft.text.includes(`](mesh-image:${i.digest})`),
    );
    if (existing.length + files.length > maxImages) {
      onError(t("nearby.imageLimit"));
      return;
    }
    working.current = true;
    onBusy(true);
    const { selectionStart: start, selectionEnd: end } = field;
    try {
      const images = existing.slice(),
        tags = [];
      for (const source of files) {
        const file =
          typeof source === "string"
            ? new File(
                [await api.droppedImage(source)],
                source.split(/[\\/]/).pop() ?? "image",
              )
            : source;
        if (!field.isConnected) return;

        const image = await prepareForumImage(file);
        if (!images.some((i) => i.digest === image.digest)) images.push(image);
        const alt = file.name.replace(/[[\]\r\n]/g, " ").slice(0, 80);
        tags.push(`![${alt}](mesh-image:${image.digest})`);
      }
      if (field.isConnected)
        onChange({
          ...draft,
          markdown: true,
          images,
          text:
            draft.text.slice(0, start) +
            tags.join("\n") +
            draft.text.slice(end),
        });
    } catch {
      if (field.isConnected) onError(t("nearby.imageError"));
    } finally {
      working.current = false;
      onBusy(false);
    }
  };
  const native = useRef(add);
  useLayoutEffect(() => {
    native.current = add;
  });
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let active = true;
    const listener = getCurrentWebview()
      .onDragDropEvent(({ payload }) => {
        if (!active || payload.type !== "drop") return;
        const rect = input.current?.getBoundingClientRect();
        if (!rect) return;
        const x = payload.position.x / window.devicePixelRatio,
          y = payload.position.y / window.devicePixelRatio;
        if (
          x >= rect.left &&
          x <= rect.right &&
          y >= rect.top &&
          y <= rect.bottom
        )
          void native.current(payload.paths);
      })
      .catch(() => undefined);
    return () => {
      active = false;
      void listener.then((stop) => stop?.());
    };
  }, []);
  const change = (e: FormEvent<HTMLTextAreaElement>) =>
    onChange({ ...draft, text: e.currentTarget.value });
  return (
    <>
      <label className="grid gap-2 text-sm">
        {t("nearby.text")}
        <textarea
          ref={input}
          autoFocus
          disabled={disabled}
          value={draft.text}
          onChange={change}
          rows={7}
          maxLength={8192}
          className="rounded-md border bg-background p-3"
          onPaste={(e) => {
            const files = Array.from(e.clipboardData.files);
            if (files.length) {
              e.preventDefault();
              void add(files);
            }
          }}
          onDragOver={(e) => {
            if (e.dataTransfer.types.includes("Files")) e.preventDefault();
          }}
          onDrop={(e) => {
            if (e.dataTransfer.types.includes("Files")) {
              e.preventDefault();
              void add(Array.from(e.dataTransfer.files));
            }
          }}
        />
      </label>
      <div className="flex items-center gap-3">
        <label className="flex items-center gap-1 text-sm">
          <input
            type="checkbox"
            checked={draft.markdown}
            disabled={
              disabled ||
              draft.images.some((i) => draft.text.includes(i.digest))
            }
            onChange={(e) => onChange({ ...draft, markdown: e.target.checked })}
          />
          Markdown
        </label>
        <Button
          type="button"
          variant="outline"
          disabled={disabled}
          onClick={() => picker.current?.click()}
        >
          {t("nearby.addImage")}
        </Button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          accept="image/jpeg,image/png,image/webp"
          onChange={(e) => {
            void add(Array.from(e.target.files ?? []));
            e.target.value = "";
          }}
        />
      </div>
    </>
  );
}
