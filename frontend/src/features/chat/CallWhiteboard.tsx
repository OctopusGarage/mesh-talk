import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  ChevronDown,
  Download,
  Image as ImageIcon,
  Presentation,
  Send,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  useCallWhiteboard,
  type WhiteboardDrawing,
} from "@/store/callWhiteboard";
import { captureChatOwnership, useChat } from "@/store/chat";
import { rosterProjection } from "@/lib/rosterProjection";
import { shortId } from "@/lib/format";
import {
  CallWhiteboardCanvas,
  CallWhiteboardPicture,
} from "./CallWhiteboardCanvas";
import {
  renderWhiteboardSnapshot,
  saveWhiteboardSnapshot,
  sendWhiteboardSnapshot,
} from "./attachments/whiteboardSnapshot";

export function CallWhiteboard({
  onStrokeChange,
  pendingLabel,
  onCollapse,
  hidden,
  incomingControls,
}: {
  onStrokeChange?: (pending: boolean) => void;
  pendingLabel?: { value: string; change: (value: string) => void };
  onCollapse: () => void;
  hidden?: boolean;
  incomingControls?: (saving: boolean) => ReactNode;
}) {
  const { t } = useTranslation();
  const svg = useRef<SVGSVGElement>(null);
  const phase = useCallWhiteboard((s) => s.phase);
  const boardId = useCallWhiteboard((s) => s.boardId);
  const peer = useCallWhiteboard((s) => s.peerAccountId);
  const name = useChat(
    (s) =>
      peer &&
      (rosterProjection(s.peers).contactForAccount(peer)?.name ||
        shortId(peer, 12)),
  );
  const objects = useCallWhiteboard((s) => s.objects);
  const ended = phase === "ended";
  const connectionLost = useCallWhiteboard((s) => s.connectionLost);
  const live = useRef(false);
  const busyRef = useRef(false);
  const [unsentStroke, setUnsentStroke] = useState<WhiteboardDrawing | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<
    "previewError" | "saveError" | "sendError" | "saved" | "sent" | null
  >(null);
  const [preview, setPreview] = useState<{
    objects: typeof objects;
    blob: Blob;
    url: string;
    current: () => boolean;
  } | null>(null);
  const [savedPath, setSavedPath] = useState("");
  const [sent, setSent] = useState(false);
  const [exported, setExported] = useState<typeof objects>();
  const exportedMarks = exported === objects && (!!savedPath || sent);
  const covered = exportedMarks && !pendingLabel?.value.trim() && !unsentStroke;
  useEffect(() => {
    setPreview(null);
    setSavedPath("");
    setSent(false);
    setFeedback(null);
    setExported(undefined);
  }, [boardId, phase]);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  useEffect(
    () => () => {
      if (preview) URL.revokeObjectURL(preview.url);
    },
    [preview],
  );

  const run = async (action: "preview" | "send" | "save" | "savePrevious") => {
    if (busyRef.current) return;
    const lease = captureChatOwnership();
    const current = () =>
      live.current &&
      lease.current() &&
      useCallWhiteboard.getState().boardId === boardId &&
      useCallWhiteboard.getState().phase === phase;
    if (!current() || (preview && !preview.current())) return;
    busyRef.current = true;
    setBusy(true);
    setFeedback(null);
    const artwork = svg.current;
    try {
      if (action === "preview" && artwork) {
        const blob = await renderWhiteboardSnapshot(artwork);
        if (current()) {
          setSent(false);
          setPreview({
            objects,
            blob,
            url: URL.createObjectURL(blob),
            current,
          });
        }
      } else if (action === "save" || action === "savePrevious") {
        const blob =
          (action === "save" ? preview?.blob : undefined) ??
          (artwork && (await renderWhiteboardSnapshot(artwork)));
        if (!blob || !current()) return;
        const path = await saveWhiteboardSnapshot(blob, current);
        if (path && current()) {
          setExported(
            action === "savePrevious" ? objects : (preview?.objects ?? objects),
          );
          setSavedPath(path);
          setFeedback("saved");
        }
      } else if (preview && action === "send" && peer && !sent) {
        if (
          (await sendWhiteboardSnapshot(preview.blob, peer, current)) &&
          current()
        ) {
          setExported(preview.objects);
          setFeedback("sent");
          setSent(true);
        } else if (current()) setFeedback("sendError");
      }
    } catch {
      if (current())
        setFeedback(action === "savePrevious" ? "saveError" : `${action}Error`);
    } finally {
      busyRef.current = false;
      if (live.current) setBusy(false);
    }
  };
  if (phase === "ending")
    return (
      <section hidden={hidden}>
        <p role="status" className="px-3 py-2 text-sm">
          {t("whiteboard.ending")}
        </p>
        <CallWhiteboardPicture />
      </section>
    );
  const unplaced = ended && pendingLabel?.value && (
    <label className="block px-3 pb-2 text-xs">
      {t("whiteboard.unplaced")}
      <input
        readOnly
        className="mt-1 w-full rounded border bg-background p-2"
        value={pendingLabel.value}
      />
    </label>
  );
  const notice = feedback && (
    <p
      role={feedback.endsWith("Error") ? "alert" : "status"}
      className="break-words px-3 pb-2 text-sm"
    >
      {t(`whiteboard.${feedback}`, { path: savedPath })}
    </p>
  );
  return (
    <>
      {incomingControls && (
        <div className="space-y-2 p-4">
          {!covered && (
            <p className="text-sm">{t("whiteboard.incomingHint")}</p>
          )}
          {unplaced}
          {unsentStroke && <p role="alert">{t("whiteboard.localStroke")}</p>}
          {notice}
          <div className="flex flex-wrap items-center justify-center gap-2">
            {!exportedMarks && objects.length > 0 && (
              <Button
                variant="secondary"
                disabled={busy}
                onClick={() => void run("savePrevious")}
              >
                <Download />
                {t("whiteboard.savePrevious")}
              </Button>
            )}
            {incomingControls(busy)}
          </div>
        </div>
      )}
      <section hidden={hidden} aria-label={t("whiteboard.title")}>
        <div className="flex flex-wrap items-center gap-1 px-3 py-2">
          <Presentation
            aria-hidden="true"
            className="h-4 w-4 text-muted-foreground"
          />
          <h2 className="mr-auto text-sm font-semibold">
            {t(ended ? "whiteboard.ended" : "whiteboard.title")}
          </h2>
          {ended ? (
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={useCallWhiteboard.getState().dismiss}
            >
              {t(covered ? "whiteboard.close" : "whiteboard.discard")}
            </Button>
          ) : (
            <>
              <Button
                size="sm"
                variant="ghost"
                data-board-action="collapse"
                onClick={onCollapse}
                disabled={busy || !!unsentStroke}
              >
                <ChevronDown />
                {t("whiteboard.collapse")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy || !!unsentStroke}
                onClick={useCallWhiteboard.getState().end}
              >
                {t("whiteboard.end")}
              </Button>
            </>
          )}
        </div>
        {ended && (
          <p className="px-3 pb-2 text-xs text-muted-foreground">
            {t("whiteboard.retention")}
          </p>
        )}
        {preview && (
          <>
            <img
              src={preview.url}
              alt={t("whiteboard.preview")}
              className="block aspect-video w-full object-contain"
            />
            <div className="flex flex-wrap items-center justify-end gap-2 p-2">
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setPreview(null);
                  setFeedback(null);
                }}
              >
                {t("whiteboard.back")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => void run("save")}
              >
                <Download />
                {t("whiteboard.save")}
              </Button>
              <Button
                size="sm"
                disabled={busy || !peer || sent}
                onClick={() => void run("send")}
              >
                <Send />
                {t("whiteboard.send", { name })}
              </Button>
            </div>
          </>
        )}
        <div className={preview ? "hidden" : "contents"}>
          <CallWhiteboardCanvas
            pendingLabel={pendingLabel}
            unsent={unsentStroke}
            onUnsentStroke={(stroke) => {
              setUnsentStroke(stroke);
              onStrokeChange?.(!!stroke);
            }}
            key={boardId}
            svgRef={svg}
            peerName={name || undefined}
            readOnly={ended}
          />
          <div className="flex justify-end px-3 pb-2">
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={() => void run("preview")}
            >
              <ImageIcon />
              {t("whiteboard.export")}
            </Button>
          </div>
        </div>
        {ended && unsentStroke && (
          <p role="alert" className="px-3 py-2 text-sm">
            {t("whiteboard.localStroke")}
          </p>
        )}
        {!incomingControls && unplaced}
        {ended && connectionLost && (
          <p role="status" className="px-3 pb-2 text-sm">
            {t("whiteboard.lost")}
          </p>
        )}
        {!incomingControls && notice}
      </section>
    </>
  );
}
