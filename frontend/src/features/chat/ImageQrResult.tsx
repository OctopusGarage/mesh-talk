import { focusWithoutScroll } from "@/components/ui/focus-restoration";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { displayIdentity } from "@/lib/displayIdentity";
import { rosterProjection } from "@/lib/rosterProjection";
import { captureChatOwnership, useChat } from "@/store/chat";

const MAX_SCAN_EDGE = 1536;

type ScanResult =
  | { kind: "text"; value: string }
  | { kind: "account"; raw: string; value: string }
  | { kind: "link"; raw: string; value: string }
  | { kind: "none" | "error" };

function classify(value: string): ScanResult {
  if (/^[0-9a-f]{32}$/i.test(value))
    return { kind: "account", raw: value, value: value.toLowerCase() };
  if (
    /^https?:\/\//i.test(value) &&
    !/[\\\s]/u.test(value) &&
    !Array.from(value).some((character) => {
      const code = character.charCodeAt(0);
      return code < 32 || code === 127;
    })
  ) {
    try {
      const url = new URL(value);
      if (url.hostname && !url.username && !url.password)
        return { kind: "link", raw: value, value: url.href };
    } catch {
      return { kind: "text", value };
    }
  }
  return { kind: "text", value };
}

/** Mounted only by the scan action. Its worker and result belong to one image. */
export function ImageQrResult({
  url,
  unavailable = false,
  onClose,
  onOpenChat,
}: {
  url: string | null;
  unavailable?: boolean;
  onClose: () => void;
  onOpenChat: () => void | boolean;
}) {
  const { t } = useTranslation();
  const [{ current }] = useState(captureChatOwnership);
  const [result, setResult] = useState<ScanResult>();
  const [actionFailed, setActionFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [copyState, setCopyState] = useState<
    "idle" | "copying" | "copied" | "failed"
  >("idle");
  useEffect(() => {
    if (copyState !== "copied") return;
    const timer = window.setTimeout(() => setCopyState("idle"), 1600);
    return () => window.clearTimeout(timer);
  }, [copyState]);
  const decoded = useRef<HTMLParagraphElement>(null);
  useLayoutEffect(() => {
    const node = decoded.current;
    if (!node) return;
    const copy = (event: ClipboardEvent) => {
      const selection = window.getSelection();
      if (
        !selection?.rangeCount ||
        !selection.getRangeAt(0).intersectsNode(node)
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      if (
        !current() ||
        copyState === "copying" ||
        !node.contains(selection.anchorNode) ||
        !node.contains(selection.focusNode)
      )
        return;
      const text = selection.toString();
      if (!text) return;
      setCopyState("copying");
      void copySensitiveText(text, t("settings.confirmCopyPrompt"), (value) => {
        if (!event.clipboardData) throw new Error("Clipboard unavailable");
        event.clipboardData.setData("text/plain", value);
      })
        .then((copied) => {
          if (current()) setCopyState(copied ? "copied" : "idle");
        })
        .catch(() => {
          if (current()) setCopyState("failed");
        });
    };
    document.addEventListener("copy", copy, true);
    return () => document.removeEventListener("copy", copy, true);
  }, [current, result, copyState, t]);
  const [opening, setOpening] = useState(false);
  const peers = useChat((state) => state.peers);
  const myAccountId = useChat((state) => state.myAccountId);
  const canChat =
    result?.kind === "account" &&
    (result.value === myAccountId ||
      !!rosterProjection(peers).contactForAccount(result.value));

  // Keep a decoded result stable when a larger source arrives mid-inspection.
  const inspected = !!result && "value" in result;
  useEffect(() => {
    if (!current() || inspected) return;
    if (unavailable) {
      setResult({ kind: "error" });
      return;
    }
    setResult(undefined);
    let cancelled = false;
    let worker: Worker | undefined;
    const finish = (next: ScanResult) => {
      clearTimeout(timeout);
      worker?.terminate();
      worker = undefined;
      if (!cancelled && current()) setResult(next);
      cancelled = true;
    };
    const timeout = window.setTimeout(() => finish({ kind: "error" }), 15_000);
    const scan = async () => {
      if (!url) return;
      const image = new Image();
      image.src = url;
      await image.decode();
      if (cancelled || !current()) return;
      const scale = Math.min(
        1,
        MAX_SCAN_EDGE / Math.max(image.naturalWidth, image.naturalHeight),
      );
      const width = Math.max(1, Math.floor(image.naturalWidth * scale));
      const height = Math.max(1, Math.floor(image.naturalHeight * scale));
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Image pixels unavailable");
      // Transparent pixels have the same white backing as the app's QR cards.
      context.fillStyle = "#fff";
      context.fillRect(0, 0, width, height);
      context.drawImage(image, 0, 0, width, height);
      const pixels = context.getImageData(0, 0, width, height).data;
      worker = new Worker(new URL("./imageQr.worker.ts", import.meta.url), {
        type: "module",
      });
      worker.onmessage = ({ data }: MessageEvent<string | null>) =>
        finish(data === null ? { kind: "none" } : classify(data));
      worker.onerror = () => finish({ kind: "error" });
      worker.postMessage({ pixels, width, height }, [pixels.buffer]);
    };
    void scan().catch(() => finish({ kind: "error" }));
    return () => {
      cancelled = true;
      clearTimeout(timeout);
      worker?.terminate();
    };
  }, [url, current, attempt, unavailable, inspected]);

  const openChat = () => {
    if (!current() || result?.kind !== "account") return;
    const state = useChat.getState();
    if (
      result.value !== state.myAccountId &&
      !rosterProjection(state.peers).contactForAccount(result.value)
    )
      return;
    const identity = displayIdentity({
      accountId: result.value,
      accounts: state.accounts,
      peers: state.peers,
      favorites: state.favorites,
    });
    if (onOpenChat() === false) return;
    void state.open({ kind: "account", id: result.value, name: identity.name });
  };

  return (
    <section
      data-preview-panel=""
      aria-label={t("files.recognizeQr")}
      className="absolute inset-x-3 bottom-20 z-10 mx-auto max-h-[55%] max-w-md overflow-auto rounded-lg border border-border bg-popover p-4 text-popover-foreground shadow-lg"
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        if (event.key !== "Tab") event.stopPropagation();
      }}
    >
      <div className="flex items-center justify-between gap-3">
        <h2 className="font-semibold">{t("files.recognizeQr")}</h2>
        <Button
          ref={focusWithoutScroll}
          variant="ghost"
          size="sm"
          onClick={onClose}
        >
          {t("common.close")}
        </Button>
      </div>
      <div role="status" className="text-sm">
        {!result && t("files.qrScanning")}
        {result?.kind === "none" && t("files.qrNotFound")}
        {result?.kind === "error" && t("files.qrUnreadable")}
        {result?.kind === "error" && !url && (
          <p>
            {t("files.originalUnavailable")} {t("files.reopenImage")}
          </p>
        )}
        {result && "value" in result && (
          <p
            ref={decoded}
            role="region"
            tabIndex={0}
            aria-label={t("files.recognizeQr")}
            onDragStart={(event) => event.preventDefault()}
            className="max-h-[28vh] overflow-y-auto select-text whitespace-pre-wrap [overflow-wrap:anywhere] focus-visible:outline-2 focus-visible:outline-ring"
            dir="ltr"
          >
            {"raw" in result ? result.raw : result.value}
          </p>
        )}
        {result?.kind === "link" && result.raw !== result.value && (
          <p
            dir="ltr"
            className="mt-2 select-none font-medium [overflow-wrap:anywhere]"
          >
            {t("files.qrOpenLink")} → {result.value}
          </p>
        )}
      </div>
      {(result?.kind === "none" || result?.kind === "error") && url && (
        <Button
          size="sm"
          className="mt-3"
          onClick={(e) => {
            e.currentTarget
              .closest("section")
              ?.querySelector("button")
              ?.focus({ preventScroll: true });
            setResult(undefined);
            retry((value) => value + 1);
          }}
        >
          {t("common.retry")}
        </Button>
      )}
      {actionFailed && (
        <p role="alert" className="text-sm">
          {t("files.qrOpenFailed")}
        </p>
      )}
      {result?.kind === "link" && (
        <Button
          size="sm"
          className="mt-3"
          aria-disabled={opening}
          aria-busy={opening}
          onClick={() => {
            if (!current() || opening) return;
            setOpening(true);
            setActionFailed(false);
            void openUrl(result.value)
              .catch(() => {
                if (current()) setActionFailed(true);
              })
              .finally(() => {
                if (current()) setOpening(false);
              });
          }}
        >
          {t("files.qrOpenLink")}
        </Button>
      )}
      {canChat && (
        <Button size="sm" className="mt-3" onClick={openChat}>
          {t("files.qrOpenChat")}
        </Button>
      )}
      {result && "value" in result && (
        <Button
          className="mt-3 ml-2"
          size="sm"
          variant="ghost"
          aria-disabled={copyState === "copying"}
          aria-busy={copyState === "copying"}
          onClick={() => {
            if (!current() || copyState === "copying") return;
            setCopyState("copying");
            void copySensitiveText(
              "raw" in result ? result.raw : result.value,
              t("settings.confirmCopyPrompt"),
            )
              .then((copied) => {
                if (current()) setCopyState(copied ? "copied" : "idle");
              })
              .catch(() => {
                if (current()) setCopyState("failed");
              });
          }}
        >
          {t("common.copy")}
        </Button>
      )}
      {copyState === "copied" && (
        <span role="status" className="ml-2 text-sm">
          {t("common.copied")}
        </span>
      )}
      {copyState === "failed" && <p role="alert">{t("common.copyFailed")}</p>}
    </section>
  );
}
