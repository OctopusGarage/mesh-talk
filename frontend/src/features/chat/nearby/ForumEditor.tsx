import {
  useRef,
  useState,
  useEffect,
  useLayoutEffect,
  type FormEvent,
} from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { nearbyApi } from "@/lib/api/nearby";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Eye, ImagePlus, Pencil, X } from "lucide-react";
import { ForumBody } from "./ForumBody";
import {
  packForumBody,
  maxImages,
  prepareForumImage,
  type ForumImage,
} from "./forumContent";

import { titledText } from "./postPresentation";
export interface ForumDraft {
  title: string;
  text: string;
  images: ForumImage[];
  markdown: boolean;
  id: string;
  revision: number;
}

export type ForumSelection = {
  field: "title" | "body";
  bodyScroll?: number;
  start: number;
  end: number;
  direction: "forward" | "backward" | "none";
};
export function ForumEditor({
  interruption,
  reviewing = false,
  previewState,
  selection,
  draft,
  api,
  disabled,
  onChange,
  onBusy,
  onError,
}: {
  interruption?: [string, (name: string) => void];
  reviewing?: boolean;
  previewState?: { current: boolean };
  selection?: { current: ForumSelection | null };
  draft: ForumDraft;
  api: ReturnType<typeof nearbyApi>;
  disabled: boolean;
  onChange: (draft: ForumDraft) => void;
  onBusy: (busy: boolean) => void;
  onError: (error: string) => void;
}) {
  const { t } = useTranslation();
  const localInterruption = useState("");
  const [interrupted, setInterrupted] = interruption ?? localInterruption;
  const [preview, setPreview] = useState(previewState?.current ?? false);
  const [dropFailed, setDropFailed] = useState(false);
  const returnFromPreview = useRef(false);
  const restored = useRef(false);
  const packed =
    preview &&
    packForumBody(
      titledText(draft.text, draft.title, draft.markdown),
      draft.markdown,
      draft.images,
    );
  const input = useRef<HTMLTextAreaElement>(null);
  const title = useRef<HTMLInputElement>(null);
  function remember(
    field: "title" | "body",
    node: HTMLInputElement | HTMLTextAreaElement,
  ) {
    if (selection)
      selection.current = {
        field,
        bodyScroll: input.current?.scrollTop ?? selection.current?.bodyScroll,
        start: node.selectionStart ?? 0,
        end: node.selectionEnd ?? 0,
        direction: node.selectionDirection ?? "none",
      };
  }
  useLayoutEffect(() => {
    if (reviewing) {
      if (preview) {
        setPreview(false);
        if (previewState) previewState.current = false;
      }
      restored.current = false;
      returnFromPreview.current = true;
      return;
    }
    if (disabled || restored.current || preview) return;
    restored.current = true;
    const saved = selection?.current;
    const node = saved?.field === "body" ? input.current : title.current;
    if (!node) return;
    if (saved) node.setSelectionRange(saved.start, saved.end, saved.direction);
    const active = document.activeElement;
    if (
      returnFromPreview.current ||
      active === document.body ||
      active === node.closest("[data-active-workspace]") ||
      active === node.closest("[data-forum-surface]")
    )
      node.focus({ preventScroll: true });
    returnFromPreview.current = false;
    if (input.current && saved?.bodyScroll != null)
      input.current.scrollTop = saved.bodyScroll;
  }, [selection, disabled, preview, reviewing, previewState]);
  const picker = useRef<HTMLInputElement>(null);
  const working = useRef<null | (() => void)>(null);
  useLayoutEffect(
    () => () => {
      working.current?.();
      working.current = null;
    },
    [],
  );
  // Keep the signed Markdown and persisted draft canonical. The textarea uses
  // short local references, including for selection offsets during insertion.
  const aliases = draft.images.map(({ digest }, index) => {
    let key = "photo-" + (index + 1);
    while (draft.text.includes("](" + key + ")")) key += "-";
    return { full: "](mesh-image:" + digest + ")", short: "](" + key + ")" };
  });
  const visibleText = aliases.reduce(
    (text, a) => text.split(a.full).join(a.short),
    draft.text,
  );
  const expand = (value: string) =>
    aliases.reduce((text, a) => text.split(a.short).join(a.full), value);
  const add = async (files: (File | string)[]) => {
    const field = input.current;
    if (!field || disabled || working.current || !files.length) return;
    const names = files
      .slice(0, maxImages)
      .map((file) =>
        (typeof file === "string"
          ? file.split(/[\\/]/).pop()
          : file.name
        )?.slice(0, 100),
      )
      .join(", ");
    const finish = () => {
      setInterrupted(names);
      onBusy(false);
    };
    const current = () => working.current === finish && field.isConnected;
    const existing = draft.images.filter((i) =>
      draft.text.includes(`](mesh-image:${i.digest})`),
    );
    if (existing.length + files.length > maxImages) {
      onError(t("nearby.imageLimit"));
      return;
    }
    setInterrupted("");
    working.current = finish;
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
        if (!current()) return;

        const image = await prepareForumImage(file);
        if (!current()) return;
        if (!images.some((i) => i.digest === image.digest)) images.push(image);
        const alt = file.name.replace(/[[\]\r\n]/g, " ").slice(0, 80);
        tags.push(`![${alt}](mesh-image:${image.digest})`);
      }
      if (current())
        onChange({
          ...draft,
          markdown: true,
          images,
          text: expand(
            visibleText.slice(0, start) +
              tags.join("\n") +
              visibleText.slice(end),
          ),
        });
    } catch {
      if (current()) onError(t("nearby.imageError"));
    } finally {
      if (working.current === finish) {
        working.current = null;
        onBusy(false);
      }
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
        if (
          !active ||
          payload.type !== "drop" ||
          !payload.position ||
          !Number.isFinite(payload.position.x) ||
          !Number.isFinite(payload.position.y)
        )
          return;
        const rect = input.current?.getBoundingClientRect();
        if (!rect) return;
        const x = payload.position.x / window.devicePixelRatio,
          y = payload.position.y / window.devicePixelRatio;
        if (
          x >= rect.left &&
          x <= rect.right &&
          y >= rect.top &&
          y <= rect.bottom &&
          document.elementFromPoint(x, y) === input.current
        )
          void native.current(payload.paths);
      })
      .then((stop) => {
        if (active) setDropFailed(false);
        return stop;
      })
      .catch(() => {
        if (active) setDropFailed(true);
      });
    return () => {
      active = false;
      void listener.then((stop) => stop?.());
    };
  }, []);
  const change = (e: FormEvent<HTMLTextAreaElement>) =>
    onChange({ ...draft, text: expand(e.currentTarget.value) });
  return (
    <>
      {interrupted && (
        <p role="alert" className="text-sm [overflow-wrap:anywhere]">
          {t("common.loadFailed")} · {interrupted}{" "}
          <button
            type="button"
            className="underline"
            disabled={disabled || preview}
            onClick={() => picker.current?.click()}
          >
            {t("common.retry")} · {t("nearby.addImage")}
          </button>{" "}
          <button
            type="button"
            className="underline"
            onClick={() => setInterrupted("")}
          >
            {t("common.dismiss")}
          </button>
        </p>
      )}
      {dropFailed && (
        <p role="alert" className="text-sm">
          {t("common.loadFailed")} · {t("nearby.addImage")}
        </p>
      )}
      {!preview && (
        <label className="grid gap-1 text-sm font-medium">
          {t("nearby.postTitle")}
          <input
            className="w-full rounded-md border bg-background px-3 py-2 font-display text-base"
            ref={title}
            onKeyDown={(e) => {
              if (
                e.key === "Enter" &&
                !e.defaultPrevented &&
                !e.nativeEvent.isComposing &&
                e.nativeEvent.keyCode !== 229
              ) {
                e.preventDefault();
                input.current?.focus();
              }
            }}
            onSelect={(e) => remember("title", e.currentTarget)}
            maxLength={80}
            value={draft.title}
            disabled={disabled}
            onChange={(e) => onChange({ ...draft, title: e.target.value })}
          />
        </label>
      )}
      <div className="min-w-0 rounded-lg border bg-background">
        <div className="flex flex-wrap items-center justify-between gap-2 border-b bg-muted/30 px-3 py-1">
          <span className="text-sm font-medium">{t("nearby.text")}</span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={disabled || !draft.text}
            aria-pressed={preview}
            onClick={() => {
              if (preview) {
                restored.current = false;
                returnFromPreview.current = true;
              }
              if (previewState) previewState.current = !preview;
              setPreview(!preview);
            }}
          >
            {preview ? <Pencil size={15} /> : <Eye size={15} />}
            {t(preview ? "nearby.edit" : "messageFavorites.preview")}
          </Button>
        </div>
        {packed && (
          <div className="min-h-40 p-3">
            <ForumBody
              body={packed.body}
              images={packed.data}
              markdown={packed.markdown}
            />
          </div>
        )}
        <label hidden={preview}>
          <span className="sr-only">{t("nearby.text")}</span>
          <textarea
            ref={input}
            onScroll={(e) => {
              if (selection?.current && e.currentTarget.getClientRects().length)
                selection.current.bodyScroll = e.currentTarget.scrollTop;
            }}
            onBlur={(e) => remember("body", e.currentTarget)}
            onSelect={(e) => remember("body", e.currentTarget)}
            disabled={disabled}
            value={visibleText}
            onChange={change}
            rows={6}
            maxLength={8192}
            className="block h-[clamp(8rem,calc(100dvh-32rem),28rem)] w-full resize-y bg-transparent p-4 text-base leading-7 focus-visible:outline-ring focus-visible:-outline-offset-2"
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
        <div className="flex flex-wrap">
          {!preview &&
            draft.images.map((image, index) => {
              const tag = aliases[index].full;
              if (!draft.text.includes(tag)) return null;
              const label =
                draft.text.match(
                  new RegExp(
                    "!\\[([^\\]\\n]*)\\]\\(mesh-image:" + image.digest + "\\)",
                  ),
                )?.[1] || t("message.image");
              return (
                <div
                  key={image.digest}
                  className="flex min-w-0 flex-[1_1_12rem] items-center gap-2 border-t px-3 py-1 text-sm"
                >
                  <img
                    alt=""
                    className="size-9 rounded object-cover"
                    src={"data:image/jpeg;base64," + image.data}
                  />
                  <span className="truncate">{label}</span>
                  <Button
                    type="button"
                    size="icon"
                    variant="ghost"
                    className="ms-auto shrink-0"
                    aria-label={t("common.remove") + " " + label}
                    disabled={disabled}
                    onClick={() => {
                      if (working.current) return;
                      const text = draft.text.replace(
                        /!\[[^\]\n]*\]\(mesh-image:([a-f0-9]{64})\)/g,
                        (match, digest) =>
                          digest === image.digest ? "" : match,
                      );
                      onChange({
                        ...draft,
                        text,
                        images: draft.images.filter((i) => i !== image),
                      });
                      input.current?.focus();
                    }}
                  >
                    <X size={16} />
                  </Button>
                </div>
              );
            })}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-3 border-t px-3 py-1">
          <label className="flex items-center gap-1 text-sm">
            <input
              type="checkbox"
              className="accent-primary"
              checked={draft.markdown}
              disabled={
                disabled ||
                preview ||
                draft.images.some((i) => draft.text.includes(i.digest))
              }
              onChange={(e) =>
                onChange({ ...draft, markdown: e.target.checked })
              }
            />
            Markdown
          </label>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={disabled || preview}
            onClick={() => picker.current?.click()}
          >
            <ImagePlus size={16} />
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
      </div>
    </>
  );
}
