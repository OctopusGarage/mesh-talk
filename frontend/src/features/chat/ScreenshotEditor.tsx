import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { isLinuxDesktop } from "@/lib/platform";
import { editorToolForKey } from "@/lib/screenshotShortcuts";
import { expandCaptureWindow } from "./screenshot/captureWindow";
import { ScreenshotToolbar } from "./screenshot/ScreenshotToolbar";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  adjustRegion,
  handlePoint,
  handles,
  hitHandle,
  regionBetween,
  toolbarPosition,
  type Adjustment,
  type Point,
  type Region,
} from "./screenshot/geometry";
import {
  colors,
  paintMark,
  type Ink,
  type Mark,
  type Tool,
} from "./screenshot/annotations";

type Drag = {
  start: Point;
  points: Point[];
  region?: Region;
  adjustment?: Adjustment;
  previous?: Region | null;
};
/** Editing stays in image pixels; confirmation hands the PNG back to the composer. */
export function ScreenshotEditor({
  bytes,
  onCancel,
  onSend,
}: {
  bytes: Uint8Array;
  onCancel: () => void;
  onSend: (bytes: Uint8Array) => Promise<void>;
}) {
  const { t } = useTranslation();
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const imageRef = useRef<HTMLImageElement | null>(null);
  const dragRef = useRef<Drag | null>(null);
  const keyboardDrag = useRef<Drag | null>(null);
  const [cursor, setCursor] = useState<Point | null>(null);
  const busy = useRef(false);
  const [ready, setReady] = useState(false);
  const [region, setRegion] = useState<Region | null>(null);
  const [marks, setMarks] = useState<Mark[]>([]);
  const [preview, setPreview] = useState<Mark | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [ink, setInk] = useState<Ink>({ color: colors[0], width: 3 });
  const [label, setLabel] = useState("");
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [lastEdit, rememberEdit] = useState({ region, marks });
  if (lastEdit.region !== region || lastEdit.marks !== marks) {
    rememberEdit({ region, marks });
    if (failure) setFailure(null);
  }
  const [layout, setLayout] = useState({
    left: 8,
    top: 8,
    canvasX: 0,
    canvasY: 0,
    scaleX: 1,
    scaleY: 1,
  });
  const invalidImageMessage = useRef(t("screenshot.invalidImage"));
  invalidImageMessage.current = t("screenshot.invalidImage");

  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const restoreFocus = () => {
      if (previous?.isConnected && previous !== document.body) previous.focus();
      else
        document
          .querySelector<HTMLTextAreaElement>(
            '[data-testid="composer"] textarea',
          )
          ?.focus();
    };
    dialogRef.current?.focus();
    // Portal images have no display identity; Linux edits the chosen image in-app.
    if (!("__TAURI_INTERNALS__" in window) || isLinuxDesktop())
      return restoreFocus;
    const restore = expandCaptureWindow(getCurrentWindow());
    return () => {
      restore();
      restoreFocus();
    };
  }, []);

  useEffect(() => {
    let active = true;
    const url = URL.createObjectURL(
      new Blob([new Uint8Array(bytes)], { type: "image/png" }),
    );
    const image = new Image();
    image.onload = () => {
      if (!active) return;
      imageRef.current = image;
      const canvas = canvasRef.current;
      if (canvas) {
        canvas.width = image.naturalWidth;
        canvas.height = image.naturalHeight;
      }
      setReady(true);
    };
    image.onerror = () => {
      if (active) setFailure(invalidImageMessage.current);
    };
    image.src = url;
    return () => {
      active = false;
      image.onload = null;
      image.onerror = null;
      URL.revokeObjectURL(url);
    };
  }, [bytes]);

  useLayoutEffect(() => {
    const measure = () => {
      const canvas = canvasRef.current;
      const toolbar = toolbarRef.current;
      if (!canvas || !toolbar) return;
      const rect = canvas.getBoundingClientRect();
      const sx = rect.width / canvas.width;
      const sy = rect.height / canvas.height;
      const selected = region
        ? {
            x: rect.left + region.x * sx,
            y: rect.top + region.y * sy,
            width: region.width * sx,
            height: region.height * sy,
          }
        : {
            x: 8,
            y: window.innerHeight - 170,
            width: window.innerWidth - 16,
            height: 0,
          };
      const position = toolbarPosition(
        selected,
        { width: window.innerWidth, height: window.innerHeight },
        { width: toolbar.offsetWidth, height: toolbar.offsetHeight },
      );
      setLayout({
        ...position,
        canvasX: rect.left,
        canvasY: rect.top,
        scaleX: sx,
        scaleY: sy,
      });
    };
    measure();
    const observer = new ResizeObserver(measure);
    if (canvasRef.current) observer.observe(canvasRef.current);
    if (toolbarRef.current) observer.observe(toolbarRef.current);
    window.addEventListener("resize", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, [ready, region, tool]);

  useEffect(() => {
    const canvas = canvasRef.current;
    const image = imageRef.current;
    if (!canvas || !image || !ready) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(image, 0, 0);
    ctx.save();
    ctx.fillStyle = "rgba(0,0,0,0.45)";
    if (!region) ctx.fillRect(0, 0, canvas.width, canvas.height);
    else {
      ctx.fillRect(0, 0, canvas.width, region.y);
      ctx.fillRect(0, region.y, region.x, region.height);
      ctx.fillRect(
        region.x + region.width,
        region.y,
        canvas.width - region.x - region.width,
        region.height,
      );
      ctx.fillRect(
        0,
        region.y + region.height,
        canvas.width,
        canvas.height - region.y - region.height,
      );
      ctx.beginPath();
      ctx.rect(region.x, region.y, region.width, region.height);
      ctx.clip();
      marks.forEach((mark) => paintMark(ctx, mark, image));
      if (preview) paintMark(ctx, preview, image);
    }
    ctx.restore();
  }, [ready, region, marks, preview]);

  const point = useCallback(
    (event: React.MouseEvent<HTMLCanvasElement>): Point => {
      const canvas = event.currentTarget;
      const rect = canvas.getBoundingClientRect();
      return {
        x: Math.max(
          0,
          Math.min(
            canvas.width,
            Math.round(
              ((event.clientX - rect.left) * canvas.width) / rect.width,
            ),
          ),
        ),
        y: Math.max(
          0,
          Math.min(
            canvas.height,
            Math.round(
              ((event.clientY - rect.top) * canvas.height) / rect.height,
            ),
          ),
        ),
      };
    },
    [],
  );
  const within = (p: Point) =>
    region &&
    p.x >= region.x &&
    p.y >= region.y &&
    p.x <= region.x + region.width &&
    p.y <= region.y + region.height;
  const imageInk = useCallback(() => {
    const canvas = canvasRef.current;
    return {
      ...ink,
      scale: canvas ? canvas.width / canvas.getBoundingClientRect().width : 1,
    };
  }, [ink]);
  const markBetween = useCallback(
    (drag: Drag, p: Point): Mark =>
      tool === "pen"
        ? { ...imageInk(), kind: "pen", points: [...drag.points, p] }
        : {
            ...imageInk(),
            kind: tool as "rect" | "ellipse" | "arrow" | "mosaic",
            from: drag.start,
            to: p,
          },
    [imageInk, tool],
  );
  const adjustmentAt = (p: Point): Adjustment | null => {
    const canvas = canvasRef.current;
    const tolerance = canvas
      ? (6 * canvas.width) / canvas.getBoundingClientRect().width
      : 6;
    return region
      ? (hitHandle(region, p, tolerance) ??
          (tool === "select" && within(p) ? "move" : null))
      : null;
  };
  const [marking, setMarking] = useState(false);
  const pointerDown = (event: React.PointerEvent<HTMLCanvasElement>) => {
    if (!ready || busy.current || keyboardDrag.current || event.button !== 0)
      return;
    setCursor(null);
    const p = point(event);
    const adjustment = adjustmentAt(p);
    if (adjustment && region) {
      event.currentTarget.setPointerCapture(event.pointerId);
      setMarking(true);
      dragRef.current = { start: p, points: [], region, adjustment };
      return;
    }
    if (tool !== "select" && !within(p)) return;
    if (tool === "text") {
      if (label.trim()) {
        setMarks((items) => [
          ...items,
          { ...imageInk(), kind: "text", at: p, value: label.trim() },
        ]);
        setLabel("");
        setFailure(null);
      }
      return;
    }
    event.currentTarget.setPointerCapture(event.pointerId);
    setMarking(true);
    dragRef.current = { start: p, points: [p], previous: region };
    if (tool === "select") {
      setRegion({ ...p, width: 0, height: 0 });
    }
  };
  const pointerMove = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    const p = point(event);
    if (!drag) {
      const adjustment = adjustmentAt(p);
      event.currentTarget.style.cursor = adjustment
        ? adjustment === "move"
          ? "move"
          : `${adjustment}-resize`
        : "crosshair";
      return;
    }
    if (drag.region && drag.adjustment)
      setRegion(
        adjustRegion(
          drag.region,
          drag.adjustment,
          { x: p.x - drag.start.x, y: p.y - drag.start.y },
          event.currentTarget,
        ),
      );
    else if (tool === "select") setRegion(regionBetween(drag.start, p));
    else {
      if (tool === "pen") drag.points.push(p);
      setPreview(markBetween(drag, p));
    }
  };
  const pointerUp = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    const p = point(event);
    dragRef.current = null;
    setMarking(false);
    event.currentTarget.releasePointerCapture(event.pointerId);
    if (drag.region && drag.adjustment)
      setRegion(
        adjustRegion(
          drag.region,
          drag.adjustment,
          { x: p.x - drag.start.x, y: p.y - drag.start.y },
          event.currentTarget,
        ),
      );
    else if (tool === "select") {
      const next = regionBetween(drag.start, p);
      setRegion(
        next.width >= 4 && next.height >= 4 ? next : (drag.previous ?? null),
      );
    } else setMarks((items) => [...items, markBetween(drag, p)]);
    setPreview(null);
  };
  const cancelMark = useCallback(() => {
    const drag = dragRef.current;
    if (!drag && !keyboardDrag.current) return false;
    if (drag) setRegion(drag.region ?? drag.previous ?? null);
    dragRef.current = null;
    keyboardDrag.current = null;
    setMarking(false);
    setPreview(null);
    return true;
  }, []);
  useLayoutEffect(() => {
    if (tool === "text") toolbarRef.current?.querySelector("input")?.focus();
  }, [tool]);
  const encoding = useRef<AbortController | null>(null);
  useEffect(() => () => encoding.current?.abort(), []);
  const [discarding, askDiscard] = useState(false);
  const cancel = useCallback(() => {
    // System clipboard writes cannot be retracted. Invalidate staging before
    // dismissing, even when the browser still owns a permission prompt.
    encoding.current?.abort();
    onCancel();
  }, [onCancel]);
  const requestCancel = useCallback(() => {
    if (cancelMark()) {
      dialogRef.current?.focus();
      return;
    }
    if (marks.length || label.trim()) {
      if (busy.current) {
        encoding.current?.abort();
        encoding.current = null;
        busy.current = false;
        setSending(false);
        setFailure(t("screenshot.confirmAgain"));
      }
      askDiscard(true);
    } else cancel();
  }, [cancelMark, marks.length, label, cancel, t]);
  const confirm = useCallback(async () => {
    const image = imageRef.current;
    if (
      !image ||
      !region ||
      region.width < 4 ||
      region.height < 4 ||
      busy.current ||
      dragRef.current ||
      keyboardDrag.current
    )
      return;
    if (label.trim()) {
      setTool("text");
      setFailure(t("screenshot.placeText"));
      return;
    }
    busy.current = true;
    const controller = new AbortController();
    encoding.current = controller;
    setSending(true);
    setFailure(null);
    let clipboardWritten = false;
    try {
      const output = document.createElement("canvas");
      output.width = region.width;
      output.height = region.height;
      const ctx = output.getContext("2d");
      if (!ctx) throw new Error("Canvas unavailable");
      ctx.drawImage(
        image,
        region.x,
        region.y,
        region.width,
        region.height,
        0,
        0,
        region.width,
        region.height,
      );
      ctx.translate(-region.x, -region.y);
      marks.forEach((mark) => paintMark(ctx, mark, image));
      const png = encodeScreenshot(output, controller.signal);
      // ClipboardItem construction can throw before Promise.all subscribes.
      void png.catch(() => {});
      // Start the clipboard write during the confirmation gesture. WebKit needs
      // user activation even though PNG encoding completes asynchronously.
      const copied = navigator.clipboard.write([
        new ClipboardItem({ "image/png": png }),
      ]);
      const [blob] = await Promise.all([png, copied]);
      clipboardWritten = true;
      const bytes = new Uint8Array(await blob.arrayBuffer());
      if (!controller.signal.aborted) await onSend(bytes);
    } catch (error) {
      if (!controller.signal.aborted)
        setFailure(
          clipboardWritten
            ? t("screenshot.stageFailed") +
                " " +
                (error instanceof Error ? error.message : String(error))
            : t("screenshot.copyFailed") +
                " " +
                (error instanceof Error ? error.message : String(error)),
        );
    } finally {
      controller.abort();
      if (encoding.current === controller) {
        encoding.current = null;
        busy.current = false;
        setSending(false);
      }
    }
  }, [region, marks, onSend, label, t]);

  useEffect(() => {
    const keyboard = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      if (discarding) {
        if (event.key === "Escape" && !event.repeat) {
          event.preventDefault();
          event.stopPropagation();
          askDiscard(false);
          dialogRef.current?.focus();
        }
        if (event.key === "Tab") {
          event.preventDefault();
          const choices =
            dialogRef.current?.querySelectorAll<HTMLButtonElement>(
              "[data-discard-choice]",
            );
          if (choices?.length === 2)
            choices[document.activeElement === choices[0] ? 1 : 0].focus();
        }
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (!event.repeat) requestCancel();
        return;
      }
      if (dragRef.current) {
        if (event.key === "Tab") event.preventDefault();
        return;
      }
      const input =
        event.target instanceof HTMLElement &&
        !!event.target.closest("input, textarea, [contenteditable=true]");
      if (
        input &&
        event.key === "Enter" &&
        !event.repeat &&
        tool === "text" &&
        label.trim() &&
        region &&
        !busy.current
      ) {
        event.preventDefault();
        event.stopPropagation();
        const at = {
          x: region.x + Math.floor(region.width / 4),
          y: region.y + Math.floor(region.height / 2),
        };
        setMarks((items) => [
          ...items,
          { ...imageInk(), kind: "text", at, value: label.trim() },
        ]);
        setLabel("");
        setFailure(null);
        dialogRef.current?.focus();
        return;
      }
      const interactive =
        event.target instanceof HTMLElement &&
        !!event.target.closest(
          "button, input, textarea, select, a, [role=button], [contenteditable=true]",
        );
      const image = imageRef.current;
      if (
        region &&
        image &&
        !interactive &&
        !busy.current &&
        !event.metaKey &&
        !event.ctrlKey &&
        !event.altKey &&
        tool !== "select" &&
        tool !== "text" &&
        (event.key === " " ||
          ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(
            event.key,
          ))
      ) {
        event.preventDefault();
        event.stopPropagation();
        const p = cursor ?? {
          x: region.x + Math.floor(region.width / 2),
          y: region.y + Math.floor(region.height / 2),
        };
        const drag = keyboardDrag.current;
        if (event.key === " ") {
          if (event.repeat) return;
          setCursor(p);
          setMarking(!drag);
          if (!drag) keyboardDrag.current = { start: p, points: [p] };
          else {
            const mark = markBetween(drag, p);
            setMarks((items) => [...items, mark]);
            setPreview(null);
            keyboardDrag.current = null;
          }
        } else {
          const step = event.shiftKey ? 10 : 1;
          const next = {
            x: Math.max(
              region.x,
              Math.min(
                region.x + region.width,
                p.x +
                  (event.key === "ArrowRight"
                    ? step
                    : event.key === "ArrowLeft"
                      ? -step
                      : 0),
              ),
            ),
            y: Math.max(
              region.y,
              Math.min(
                region.y + region.height,
                p.y +
                  (event.key === "ArrowDown"
                    ? step
                    : event.key === "ArrowUp"
                      ? -step
                      : 0),
              ),
            ),
          };
          setCursor(next);
          if (drag) {
            if (tool === "pen") drag.points.push(next);
            setPreview(markBetween(drag, next));
          }
        }
        return;
      }
      if (keyboardDrag.current && event.key === "Tab") {
        // Stay on the canvas until Space commits the mark or Escape abandons it.
        event.preventDefault();
        dialogRef.current?.focus();
        return;
      }
      if (keyboardDrag.current) {
        if (!interactive) event.preventDefault();
        return;
      }
      if (
        image &&
        !busy.current &&
        !dragRef.current &&
        !interactive &&
        !event.altKey
      ) {
        const bounds = {
          width: image.naturalWidth,
          height: image.naturalHeight,
        };
        if (
          (event.metaKey || event.ctrlKey) &&
          event.key.toLowerCase() === "a" &&
          !event.shiftKey
        ) {
          event.preventDefault();
          event.stopPropagation();
          if (!label.trim()) setTool("select");
          setCursor(null);
          setRegion({ x: 0, y: 0, ...bounds });
          return;
        }
        if (
          region &&
          !event.metaKey &&
          !event.ctrlKey &&
          ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(
            event.key,
          )
        ) {
          event.preventDefault();
          event.stopPropagation();
          const x =
            event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
          const y =
            event.key === "ArrowUp" ? -1 : event.key === "ArrowDown" ? 1 : 0;
          setRegion(
            adjustRegion(
              region,
              event.shiftKey ? "se" : "move",
              { x, y },
              bounds,
            ),
          );
          return;
        }
      }
      if (event.repeat && event.key !== "Tab") return;
      const shortcutTool = editorToolForKey(event);
      if (
        shortcutTool &&
        !input &&
        !busy.current &&
        (region || shortcutTool === "select")
      ) {
        event.preventDefault();
        event.stopPropagation();
        setCursor(null);
        if (label.trim()) {
          toolbarRef.current?.querySelector("input")?.focus();
          return;
        }
        setTool(shortcutTool);
        if (shortcutTool !== "text") dialogRef.current?.focus();
        return;
      }
      if (event.key === "Enter" && !interactive) {
        event.preventDefault();
        event.stopPropagation();
        void confirm();
      }
      if (
        (event.metaKey || event.ctrlKey) &&
        event.key.toLowerCase() === "z" &&
        !event.shiftKey &&
        !event.altKey &&
        !input &&
        !busy.current
      ) {
        event.preventDefault();
        setMarks((items) => (items.length ? items.slice(0, -1) : items));
      }
      if (event.key === "Tab") {
        const buttons = Array.from(
          dialogRef.current?.querySelectorAll<HTMLElement>(
            "button:not(:disabled), input:not(:disabled)",
          ) ?? [],
        );
        const first = buttons[0];
        const last = buttons[buttons.length - 1];
        if (document.activeElement === dialogRef.current) {
          event.preventDefault();
          (event.shiftKey ? last : first)?.focus();
        } else if (document.activeElement === (event.shiftKey ? first : last)) {
          event.preventDefault();
          dialogRef.current?.focus();
        }
      }
    };
    window.addEventListener("keydown", keyboard, true);
    return () => window.removeEventListener("keydown", keyboard, true);
  }, [
    confirm,
    discarding,
    requestCancel,
    region,
    tool,
    label,
    imageInk,
    cursor,
    markBetween,
  ]);

  const visibleRegion = region && {
    left: layout.canvasX + region.x * layout.scaleX,
    top: layout.canvasY + region.y * layout.scaleY,
    width: region.width * layout.scaleX,
    height: region.height * layout.scaleY,
  };
  return (
    <div
      ref={dialogRef}
      tabIndex={-1}
      data-testid="screenshot-editor"
      role="dialog"
      aria-modal="true"
      aria-label={t("screenshot.editorTitle")}
      className="fixed inset-0 z-[100] select-none overflow-hidden bg-black text-neutral-800 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-emerald-400"
      onContextMenu={(event) => {
        if (event.target !== canvasRef.current) return;
        event.preventDefault();
        if (cancelMark()) return;
        if (!busy.current && !marks.length && !label.trim()) onCancel();
      }}
    >
      <div className="absolute inset-0 flex items-center justify-center overflow-hidden">
        <canvas
          ref={canvasRef}
          data-testid="screenshot-canvas"
          onPointerDown={pointerDown}
          onPointerMove={pointerMove}
          onPointerUp={pointerUp}
          onPointerCancel={() => {
            if (dragRef.current) cancelMark();
          }}
          className="max-h-full max-w-full cursor-crosshair touch-none"
          aria-label={t("screenshot.canvasLabel")}
        />
      </div>
      {!region && !failure && (
        <p className="pointer-events-none absolute left-1/2 top-8 -translate-x-1/2 rounded bg-black/75 px-4 py-2 text-sm text-white">
          {t("screenshot.editorHint")} · {t("screenshot.confirm")}
        </p>
      )}
      {visibleRegion && (
        <>
          <div
            className="pointer-events-none absolute border border-[#07c160]"
            style={visibleRegion}
          />
          <output
            data-testid="screenshot-dimensions"
            className="pointer-events-none absolute rounded bg-black/75 px-2 py-1 text-xs tabular-nums text-white"
            style={{
              left: Math.max(
                8,
                Math.min(window.innerWidth - 144, visibleRegion.left),
              ),
              top:
                tool !== "text" && tool !== "select"
                  ? 4
                  : Math.max(
                      8,
                      Math.min(window.innerHeight - 32, visibleRegion.top - 30),
                    ),
            }}
          >
            {region.width} × {region.height}
          </output>
          {tool !== "text" && tool !== "select" && (
            <p className="pointer-events-none absolute inset-x-2 top-9 mx-auto w-fit max-w-full rounded bg-black/80 p-1 text-xs text-white">
              {t("screenshot.drawKeys")}
            </p>
          )}
          {cursor && (
            <output
              className="pointer-events-none absolute size-3 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-white bg-black ring-1 ring-black"
              style={{
                left: layout.canvasX + cursor.x * layout.scaleX,
                top: layout.canvasY + cursor.y * layout.scaleY,
              }}
            >
              <span className="sr-only">
                X {cursor.x}, Y {cursor.y}
              </span>
            </output>
          )}
          {handles.map((handle) => {
            const p = handlePoint(region, handle);
            return (
              <span
                key={handle}
                aria-hidden="true"
                className="pointer-events-none absolute h-[7px] w-[7px] -translate-x-1/2 -translate-y-1/2 border border-[#07c160] bg-white"
                style={{
                  left: layout.canvasX + p.x * layout.scaleX,
                  top: layout.canvasY + p.y * layout.scaleY,
                }}
              />
            );
          })}
        </>
      )}
      <ScreenshotToolbar
        ref={toolbarRef}
        position={{ left: layout.left, top: layout.top }}
        selected={
          !marking && !!region && region.width >= 4 && region.height >= 4
        }
        sending={sending}
        tool={tool}
        setTool={(value) => {
          if (!dragRef.current && !keyboardDrag.current) {
            setCursor(null);
            setTool(value);
            if (value !== "text") dialogRef.current?.focus();
          }
        }}
        ink={ink}
        setInk={setInk}
        label={label}
        setLabel={(value) => {
          setLabel(value);
          setFailure(null);
        }}
        canUndo={!marking && marks.length > 0}
        onUndo={() => setMarks((items) => items.slice(0, -1))}
        onCancel={requestCancel}
        onConfirm={() => void confirm()}
        failure={failure}
      />
      {discarding && (
        <div className="absolute inset-0 grid grid-rows-1 place-items-center bg-black/60">
          <div
            role="alertdialog"
            aria-modal="true"
            aria-label={t("notes.discardPrompt")}
            className="max-h-full max-w-full overflow-y-auto break-words rounded-xl bg-white p-4 text-sm"
          >
            <p>{t("notes.discardPrompt")}</p>
            <div className="mt-3 flex flex-wrap justify-end gap-3">
              <button
                data-discard-choice
                autoFocus
                className="rounded border px-3 py-2"
                onClick={() => {
                  askDiscard(false);
                  dialogRef.current?.focus();
                }}
              >
                {t("common.cancel")}
              </button>
              <button
                data-discard-choice
                className="rounded bg-red-700 px-3 py-2 text-white"
                onClick={cancel}
              >
                {t("notes.discard")}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

// Chromium can defer main-thread canvas encoding until an idle period. Keep
// one encoder for this confirmation only and transfer ownership of its pixels.
async function encodeScreenshot(
  canvas: HTMLCanvasElement,
  signal: AbortSignal,
) {
  if (
    typeof Worker !== "undefined" &&
    typeof createImageBitmap === "function" &&
    typeof OffscreenCanvas !== "undefined" &&
    typeof OffscreenCanvas.prototype.convertToBlob === "function"
  ) {
    const bitmap = await createImageBitmap(canvas);
    let worker: Worker | undefined;
    let timeout: number | undefined;
    try {
      signal.throwIfAborted();
      worker = new Worker(
        new URL("./screenshot/encode.worker.ts", import.meta.url),
        { type: "module" },
      );
      const encoder = worker;
      return await new Promise<Blob>((resolve, reject) => {
        const fail = () => reject(new Error("PNG encoding failed"));
        signal.addEventListener("abort", fail, { once: true });
        timeout = window.setTimeout(fail, 15000);
        encoder.onmessage = ({ data }: MessageEvent<Blob | null>) =>
          data ? resolve(data) : fail();
        encoder.onerror = fail;
        encoder.onmessageerror = fail;
        encoder.postMessage(bitmap, [bitmap]);
      });
    } finally {
      clearTimeout(timeout);
      worker?.terminate();
      bitmap.close();
    }
  }
  return new Promise<Blob>((resolve, reject) =>
    canvas.toBlob(
      (value) =>
        value ? resolve(value) : reject(new Error("PNG encoding failed")),
      "image/png",
    ),
  );
}
