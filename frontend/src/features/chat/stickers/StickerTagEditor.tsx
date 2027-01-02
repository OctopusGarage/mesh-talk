import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { chat } from "@/lib/api/chat";
import { isMacOverlay } from "@/lib/platform";
import {
  identity,
  stickerTag,
  type PersonalStickers,
  type Saved,
} from "@/lib/personalStickers";

// A suggested tag stays in this editor until the user accepts it. It is
// never inserted into the outgoing filename or the author's description.
async function suggest(
  lib: PersonalStickers,
  row: Saved,
  current: () => boolean,
) {
  const source = await lib.read(row);
  if (!current()) return "";
  const image = new Image();
  image.src = source.url;
  await image.decode();
  if (!current()) return "";
  const canvas = document.createElement("canvas");
  const scale = Math.min(
    1,
    1280 / Math.max(image.naturalWidth, image.naturalHeight),
  );
  canvas.width = Math.max(1, Math.floor(image.naturalWidth * scale));
  canvas.height = Math.max(1, Math.floor(image.naturalHeight * scale));
  const ctx = canvas.getContext("2d");
  if (!ctx) return "";
  ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
  const png = canvas.toDataURL("image/png").split(",")[1];
  lib.check();
  return stickerTag(await chat.recognizeImageText(lib.scope.owner, png));
}

export function StickerTagEditor({
  unavailable,
  lib,
  row,
  close,
}: {
  lib: PersonalStickers;
  row: Saved;
  unavailable?: boolean;
  close: () => void;
}) {
  const { t } = useTranslation();
  const meta = identity(row);
  const [value, setValue] = useState(row.tag ?? meta.label ?? "");
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const changed = useRef(false);
  useEffect(() => {
    input.current?.focus();
    let active = true;
    const current = () => active && !changed.current && lib.current();
    if (!row.tag && !identity(row).label && isMacOverlay())
      void suggest(lib, row, current)
        .then((v) => {
          if (current() && v) setValue(v);
        })
        .catch(() => {});
    return () => {
      active = false;
    };
  }, [lib, row]);
  useEffect(() => {
    if (failed && !busy) input.current?.focus();
  }, [failed, busy]);
  const save = async () => {
    if (unavailable || busy) return;
    changed.current = true;
    setBusy(true);
    try {
      await lib.setTag(row.hash, value);
      close();
    } catch {
      setFailed(true);
      setBusy(false);
    }
  };
  return (
    <div
      className="min-h-0 overflow-y-auto space-y-2 p-3 text-sm"
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (
          e.key === "Escape" ||
          (e.key === "Enter" && e.target === input.current)
        ) {
          e.preventDefault();
          e.stopPropagation();
          if (!busy) {
            if (e.key === "Escape") close();
            else void save();
          }
        }
      }}
    >
      <label className="block font-medium" htmlFor="private-sticker-tag">
        {t("personalStickers.tag")}
      </label>
      <input
        id="private-sticker-tag"
        className="h-9 w-full rounded-md border bg-background px-2"
        ref={input}
        value={value}
        maxLength={80}
        disabled={busy}
        onCompositionStart={() => {
          changed.current = true;
        }}
        onChange={(e) => {
          changed.current = true;
          setValue(e.target.value);
        }}
      />
      <p
        role={failed || unavailable ? "alert" : undefined}
        className="text-xs text-muted-foreground"
      >
        {t(
          unavailable
            ? "files.unavailable"
            : failed
              ? "personalStickers.failed"
              : "personalStickers.tagHint",
        )}
      </p>
      <div className="flex justify-end gap-2">
        <button
          type="button"
          className="rounded-md px-3 py-1.5 hover:bg-accent"
          disabled={busy}
          onClick={close}
        >
          {t("common.cancel")}
        </button>
        <button
          type="button"
          className="rounded-md bg-primary px-3 py-1.5 text-primary-foreground"
          disabled={busy || unavailable}
          onClick={() => void save()}
        >
          {t("common.save")}
        </button>
      </div>
    </div>
  );
}
