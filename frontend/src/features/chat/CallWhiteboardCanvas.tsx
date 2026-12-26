import {
  memo,
  useEffect,
  useRef,
  useId,
  type KeyboardEvent,
  useState,
  type PointerEvent,
  type RefObject,
} from "react";
import { ArrowUpRight, Pen, Type, Undo2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  useCallWhiteboard,
  WHITEBOARD_WIDTH,
  WHITEBOARD_HEIGHT,
  WHITEBOARD_MAX_POINTS,
  WHITEBOARD_AUTHOR_LIMIT,
  WHITEBOARD_MAX_TEXT,
  type WhiteboardDrawing,
  type WhiteboardPoint,
} from "@/store/callWhiteboard";

const viewBox = `0 0 ${WHITEBOARD_WIDTH} ${WHITEBOARD_HEIGHT}`;
const tools = { pen: Pen, arrow: ArrowUpRight, text: Type } as const;
type Tool = keyof typeof tools;

// Keep the same geometry in the live picture and its exported SVG clone.
function fitLabel(label: SVGTextElement, anchor: WhiteboardPoint) {
  label.setAttribute("x", String(anchor.x));
  label.setAttribute("y", String(anchor.y));
  label.removeAttribute("textLength");
  let bounds = label.getBBox();
  // A collapsed board can receive marks before its SVG has a layout box.
  if (!bounds.width) {
    const context = label.ownerDocument
      .createElement("canvas")
      .getContext("2d");
    if (!context) return;
    context.font = "32px sans-serif";
    bounds = new DOMRect(
      anchor.x,
      anchor.y,
      context.measureText(label.textContent ?? "").width,
      40,
    );
  }
  const inset = 8;
  const available = WHITEBOARD_WIDTH - 2 * inset;
  if (bounds.width > available) {
    label.setAttribute("textLength", String(available));
    label.setAttribute("lengthAdjust", "spacingAndGlyphs");
  }
  const width = Math.min(bounds.width, available);
  const x = Math.max(
    inset,
    Math.min(bounds.x, WHITEBOARD_WIDTH - inset - width),
  );
  const y = Math.max(
    inset,
    Math.min(bounds.y, WHITEBOARD_HEIGHT - inset - bounds.height),
  );
  label.setAttribute("x", String(anchor.x + x - bounds.x));
  label.setAttribute("y", String(anchor.y + y - bounds.y));
}

const Mark = memo(function Mark({ drawing }: { drawing: WhiteboardDrawing }) {
  const { points, color, width, kind } = drawing;
  const [a, b] = points;
  if (!a) return null;
  if (kind === "text")
    return (
      <text
        ref={(label) => {
          if (label?.getBBox) fitLabel(label, a);
        }}
        x={a.x}
        y={a.y}
        dominantBaseline="hanging"
        fontFamily="sans-serif"
        fontSize={32}
        fill={color}
      >
        {drawing.text}
      </text>
    );
  if (kind === "pen") {
    if (!b) return <circle cx={a.x} cy={a.y} r={width / 2} fill={color} />;
    return (
      <polyline
        points={points.map((p) => `${p.x},${p.y}`).join(" ")}
        fill="none"
        stroke={color}
        strokeWidth={width}
        strokeLinejoin="round"
        strokeLinecap="round"
      />
    );
  }
  if (!b) return null;
  const ink = {
    stroke: color,
    strokeWidth: width,
    fill: "none",
    strokeLinecap: "round" as const,
  };
  let path = `M ${a.x} ${a.y} L ${b.x} ${b.y}`;
  const angle = Math.atan2(b.y - a.y, b.x - a.x);
  const head = Math.min(
    Math.hypot(b.x - a.x, b.y - a.y),
    Math.max(18, width * 4),
  );
  for (const side of [-1, 1]) {
    const theta = angle + (side * Math.PI) / 6;
    path += ` M ${b.x} ${b.y} l ${-head * Math.cos(theta)} ${-head * Math.sin(theta)}`;
  }
  return <path d={path} {...ink} />;
});

export const CallWhiteboardPicture = memo(function CallWhiteboardPicture({
  svgRef,
  peerName,
}: {
  peerName?: string;
  svgRef?: RefObject<SVGSVGElement | null>;
}) {
  const { t } = useTranslation();
  const objects = useCallWhiteboard((s) => s.objects);
  const local = useCallWhiteboard((s) => s.localAuthor);
  return (
    <svg
      ref={svgRef}
      data-testid="whiteboard-canvas"
      role="img"
      aria-label={t("whiteboard.title")}
      viewBox={viewBox}
      width={WHITEBOARD_WIDTH}
      height={WHITEBOARD_HEIGHT}
      className="block h-auto w-full"
    >
      <rect
        width={WHITEBOARD_WIDTH}
        height={WHITEBOARD_HEIGHT}
        fill="#ffffff"
      />
      {objects.map((o) => (
        <g
          key={o.id}
          data-testid="whiteboard-object"
          data-mark-id={o.id}
          data-kind={o.kind}
          data-author={o.author}
        >
          <title>
            {o.author === local
              ? t("common.you")
              : peerName || t("whiteboard.partner")}{" "}
            · {t(`whiteboard.${o.kind}`)}
          </title>
          <Mark drawing={o} />
        </g>
      ))}
    </svg>
  );
});

function position(event: PointerEvent<HTMLDivElement>): WhiteboardPoint | null {
  const bounds = event.currentTarget.getBoundingClientRect();
  if (!bounds.width || !bounds.height) return null;
  return {
    x: Math.round(
      Math.min(1, Math.max(0, (event.clientX - bounds.left) / bounds.width)) *
        WHITEBOARD_WIDTH,
    ),
    y: Math.round(
      Math.min(1, Math.max(0, (event.clientY - bounds.top) / bounds.height)) *
        WHITEBOARD_HEIGHT,
    ),
  };
}

function extend(
  drawing: WhiteboardDrawing,
  point: WhiteboardPoint,
): WhiteboardDrawing {
  let points = drawing.points;
  const last = points[points.length - 1];
  if (last.x === point.x && last.y === point.y) return drawing;
  if (drawing.kind === "pen") {
    // Keep both endpoints and reclaim intermediate samples on a long stroke.
    if (points.length >= WHITEBOARD_MAX_POINTS)
      points = points.filter((_, i) => i % 2 === 0);
    return { ...drawing, points: [...points, point] };
  }
  return { ...drawing, points: [points[0], point] };
}

export function CallWhiteboardCanvas({
  pendingLabel,
  unsent,
  onUnsentStroke,
  svgRef,
  peerName,
  readOnly = false,
}: {
  pendingLabel?: { value: string; change: (value: string) => void };
  readOnly?: boolean;
  unsent?: WhiteboardDrawing | null;
  onUnsentStroke?: (pending: WhiteboardDrawing | null) => void;
  peerName?: string;
  svgRef: RefObject<SVGSVGElement | null>;
}) {
  const { t } = useTranslation();
  const [tool, setTool] = useState<Tool>(pendingLabel?.value ? "text" : "pen");
  const [color, setColor] = useState(() =>
    useCallWhiteboard.getState().localAuthor === "caller"
      ? "#1e4d99"
      : "#913557",
  );
  const [label, updateLabel] = useState(pendingLabel?.value ?? "");
  const setLabel = (text: string) => {
    pendingLabel?.change(text);
    updateLabel(text);
  };
  const [failed, setFailed] = useState(false);
  const [draft, setDraft] = useState<WhiteboardDrawing | null>(null);

  const submitDrawing = (drawing: WhiteboardDrawing) => {
    const ok = useCallWhiteboard.getState().commit(drawing);
    setFailed(!ok);
    onUnsentStroke?.(ok ? null : drawing);
  };
  const textPointer = useRef<number | null>(null);
  const drag = useRef<{ id: number; drawing: WhiteboardDrawing } | null>(null);
  const frame = useRef<number | null>(null);
  const surface = useRef<HTMLDivElement>(null);
  const helpId = useId();
  const [cursor, setCursor] = useState<WhiteboardPoint>({
    x: WHITEBOARD_WIDTH / 2,
    y: WHITEBOARD_HEIGHT / 2,
  });
  const [focused, setFocused] = useState(false);
  const objects = useCallWhiteboard((s) => s.objects);
  const local = useCallWhiteboard((s) => s.localAuthor);
  const [showMarks, setShowMarks] = useState(false);
  const [selectedMark, setSelectedMark] = useState<{
    id: string;
    bounds?: DOMRect;
  } | null>(null);
  const selected =
    selectedMark && objects.find((o) => o.id === selectedMark.id);
  const remote = useCallWhiteboard((s) => s.remotePreview);
  const canUndo = useCallWhiteboard((s) =>
    s.objects.some((o) => o.author === s.localAuthor),
  );
  const boardId = useCallWhiteboard((s) => s.boardId);

  useEffect(
    () => () => {
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      if (drag.current && useCallWhiteboard.getState().boardId === boardId)
        useCallWhiteboard.getState().preview(null);
      drag.current = null;
    },
    [boardId],
  );

  const placeText = (p: WhiteboardPoint) => {
    if (!label.trim()) return;
    const ok = useCallWhiteboard.getState().commit({
      kind: "text",
      color,
      width: 5,
      points: [p],
      text: label.trim(),
    });
    setFailed(!ok);
    if (ok) setLabel("");
  };

  const start = (event: PointerEvent<HTMLDivElement>) => {
    setFocused(false);
    if (
      unsent ||
      event.button !== 0 ||
      drag.current ||
      textPointer.current !== null
    )
      return;
    const p = position(event);
    if (!p) return;
    if (tool === "text") {
      if (!label.trim()) return;
      event.currentTarget.setPointerCapture(event.pointerId);
      textPointer.current = event.pointerId;
      return;
    }
    const drawing = {
      kind: tool,
      color,
      width: 5,
      points: tool === "arrow" ? [p, p] : [p],
    };
    event.currentTarget.focus({ preventScroll: true });
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { id: event.pointerId, drawing };
    setDraft(drawing);
    useCallWhiteboard.getState().preview(drawing);
  };
  const move = (event: PointerEvent<HTMLDivElement>) => {
    const gesture = drag.current;
    if (!gesture || gesture.id !== event.pointerId) return;
    const p = position(event);
    if (!p) return;
    gesture.drawing = extend(gesture.drawing, p);
    if (frame.current !== null) return;
    frame.current = requestAnimationFrame(() => {
      frame.current = null;
      if (drag.current !== gesture) return;
      setDraft(gesture.drawing);
      useCallWhiteboard.getState().preview(gesture.drawing);
    });
  };
  const finish = (event: PointerEvent<HTMLDivElement>, commit: boolean) => {
    if (textPointer.current === event.pointerId) {
      textPointer.current = null;
      const point = position(event);
      if (commit && point && tool === "text" && !readOnly) placeText(point);
      return;
    }
    const gesture = drag.current;
    if (!gesture || gesture.id !== event.pointerId) return;
    drag.current = null;
    if (frame.current !== null) cancelAnimationFrame(frame.current);
    frame.current = null;
    setDraft(null);
    const board = useCallWhiteboard.getState();
    board.preview(null);
    const p = position(event);
    if (commit && p) submitDrawing(extend(gesture.drawing, p));
  };

  const cancelKeyboard = () => {
    if (drag.current?.id !== -1) return;
    drag.current = null;
    setDraft(null);
    useCallWhiteboard.getState().preview(null);
  };
  const keyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (unsent || e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229)
      return;
    if (textPointer.current !== null) {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        const id = textPointer.current;
        textPointer.current = null;
        if (e.currentTarget.hasPointerCapture?.(id))
          e.currentTarget.releasePointerCapture(id);
      }
      return;
    }
    if (
      e.key === "Escape" &&
      drag.current &&
      drag.current.id !== -1 &&
      !e.nativeEvent.isComposing
    ) {
      e.preventDefault();
      e.stopPropagation();
      const id = drag.current.id;
      drag.current = null;
      if (frame.current !== null) cancelAnimationFrame(frame.current);
      frame.current = null;
      setDraft(null);
      useCallWhiteboard.getState().preview(null);
      if (e.currentTarget.hasPointerCapture?.(id))
        e.currentTarget.releasePointerCapture(id);
      return;
    }
    if (
      e.altKey ||
      e.ctrlKey ||
      e.metaKey ||
      (drag.current && drag.current.id !== -1)
    )
      return;
    const delta = e.shiftKey ? 64 : 16;
    const offsets: Record<string, [number, number]> = {
      ArrowLeft: [-delta, 0],
      ArrowRight: [delta, 0],
      ArrowUp: [0, -delta],
      ArrowDown: [0, delta],
    };
    const offset = offsets[e.key];
    if (offset) {
      e.preventDefault();
      setFocused(true);
      const point = {
        x: Math.max(0, Math.min(WHITEBOARD_WIDTH, cursor.x + offset[0])),
        y: Math.max(0, Math.min(WHITEBOARD_HEIGHT, cursor.y + offset[1])),
      };
      setCursor(point);
      if (drag.current) {
        drag.current.drawing = extend(drag.current.drawing, point);
        setDraft(drag.current.drawing);
        useCallWhiteboard.getState().preview(drag.current.drawing);
      }
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      if (e.repeat) return;
      if (tool === "text") {
        placeText(cursor);
        return;
      }
      if (drag.current) {
        submitDrawing(drag.current.drawing);
        cancelKeyboard();
      } else {
        const drawing = {
          kind: tool,
          color,
          width: 5,
          points: tool === "arrow" ? [cursor, cursor] : [cursor],
        };
        drag.current = { id: -1, drawing };
        setDraft(drawing);
        useCallWhiteboard.getState().preview(drawing);
      }
    } else if (e.key === "Escape" && drag.current) {
      e.preventDefault();
      e.stopPropagation();
      cancelKeyboard();
    }
  };

  const marksList = objects.length > 0 && (
    <div className="mx-3 mb-2 text-xs">
      <button
        type="button"
        aria-expanded={showMarks}
        className="rounded px-2 py-1 underline"
        onClick={() => {
          setShowMarks(!showMarks);
          setSelectedMark(null);
        }}
      >
        {t("whiteboard.marks")} ({objects.length})
      </button>
      {showMarks && (
        <ol className="max-h-24 overflow-y-auto">
          {objects.map((o, i) => (
            <li key={o.id}>
              <button
                type="button"
                aria-pressed={selectedMark?.id === o.id}
                onClick={() => {
                  if (selectedMark?.id === o.id) {
                    setSelectedMark(null);
                    return;
                  }
                  const bounds =
                    o.kind === "text"
                      ? svgRef.current
                          ?.querySelector<SVGTextElement>(
                            `[data-mark-id="${o.id}"] text`,
                          )
                          ?.getBBox?.()
                      : undefined;
                  setSelectedMark({ id: o.id, bounds });
                }}
                className="max-w-full whitespace-normal px-2 py-1 text-left [overflow-wrap:anywhere] aria-pressed:underline"
              >
                {i + 1}.{" "}
                {o.author === local
                  ? t("common.you")
                  : peerName || t("whiteboard.partner")}{" "}
                · {t(`whiteboard.${o.kind}`)} {o.text}
              </button>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
  const bounds = selectedMark?.bounds;
  const highlight =
    selected &&
    (selected.kind === "text" && bounds ? (
      <rect
        x={bounds.x - 6}
        y={bounds.y - 6}
        width={bounds.width + 12}
        height={bounds.height + 12}
        rx="4"
        fill="none"
        stroke="#1e4d99"
        strokeWidth="3"
        strokeDasharray="8 4"
      />
    ) : (
      <g
        transform={`translate(${selected.points[0].x},${selected.points[0].y})`}
      >
        <circle r="17" fill="none" stroke="black" strokeWidth="4" />
        <circle r="21" fill="none" stroke="white" strokeWidth="3" />
      </g>
    ));
  if (readOnly)
    return (
      <>
        <div className="relative">
          <CallWhiteboardPicture svgRef={svgRef} peerName={peerName} />
          {unsent && (
            <svg
              data-testid="local-only-stroke"
              aria-hidden="true"
              viewBox={viewBox}
              className="pointer-events-none absolute inset-0 h-full w-full"
            >
              <Mark drawing={unsent} />
            </svg>
          )}
          {highlight && (
            <svg
              aria-hidden="true"
              viewBox={viewBox}
              className="pointer-events-none absolute inset-0 h-full w-full"
            >
              {highlight}
            </svg>
          )}
        </div>
        {marksList}
      </>
    );
  return (
    <>
      <div
        ref={surface}
        role="group"
        aria-label={t("whiteboard.title")}
        aria-describedby={helpId}
        tabIndex={0}
        onFocus={(e) => setFocused(e.currentTarget.matches(":focus-visible"))}
        onBlur={() => {
          setFocused(false);
          cancelKeyboard();
        }}
        onKeyDown={keyDown}
        className="relative touch-none select-none cursor-crosshair focus-visible:outline-2 focus-visible:outline-ring"
        onPointerDown={start}
        onPointerMove={move}
        onPointerUp={(e) => finish(e, true)}
        onPointerCancel={(e) => finish(e, false)}
        onLostPointerCapture={(e) => finish(e, false)}
      >
        <CallWhiteboardPicture svgRef={svgRef} peerName={peerName} />
        {(focused || selected) && (
          <svg
            aria-hidden="true"
            viewBox={viewBox}
            className="pointer-events-none absolute inset-0 h-full w-full"
          >
            {highlight}
            {focused && (
              <g transform={`translate(${cursor.x},${cursor.y})`}>
                <path d="M-16 0H16 M0 -16V16" stroke="white" strokeWidth="8" />
                <path d="M-16 0H16 M0 -16V16" stroke="black" strokeWidth="3" />
              </g>
            )}
          </svg>
        )}
        {(remote || draft || unsent) && (
          <svg
            aria-hidden="true"
            viewBox={viewBox}
            className="pointer-events-none absolute inset-0 h-full w-full"
            opacity={0.65}
          >
            {remote && <Mark drawing={remote} />}
            {draft && <Mark drawing={draft} />}
            {unsent && <Mark drawing={unsent} />}
          </svg>
        )}
      </div>
      <div
        className="flex flex-wrap items-center gap-1 border-t px-3 py-2"
        role="group"
        aria-label={t("whiteboard.title")}
      >
        {(Object.keys(tools) as Tool[]).map((kind) => {
          const Icon = tools[kind];
          return (
            <Button
              key={kind}
              size="sm"
              variant={kind === tool ? "secondary" : "ghost"}
              aria-label={t(`whiteboard.${kind}`)}
              title={t(`whiteboard.${kind}`)}
              aria-pressed={kind === tool}
              onClick={() => setTool(kind)}
            >
              <Icon />
              {t(`whiteboard.${kind}`)}
            </Button>
          );
        })}
        <input
          type="color"
          className="mx-2 h-7 w-8 cursor-pointer rounded bg-transparent"
          aria-label={t("whiteboard.color")}
          title={t("whiteboard.color")}
          value={color}
          onChange={(e) => setColor(e.target.value)}
        />
        <Button
          size="icon"
          variant="ghost"
          disabled={!canUndo}
          data-testid="whiteboard-undo"
          aria-label={t("whiteboard.undo")}
          title={t("whiteboard.undo")}
          onClick={() => useCallWhiteboard.getState().undo()}
        >
          <Undo2 />
        </Button>
        {tool === "text" && (
          <label className="flex grow flex-col gap-1 text-xs text-muted-foreground">
            <input
              className="rounded border bg-background px-2 py-1 text-sm text-foreground"
              aria-label={t("whiteboard.textInput")}
              placeholder={t("whiteboard.textInput")}
              value={label}
              maxLength={WHITEBOARD_MAX_TEXT}
              onChange={(e) => setLabel(e.target.value)}
              onKeyDown={(e) => {
                if (e.key !== "Escape" || e.nativeEvent.isComposing)
                  e.stopPropagation();
                if (
                  e.key === "Enter" &&
                  !e.nativeEvent.isComposing &&
                  e.nativeEvent.keyCode !== 229 &&
                  !e.repeat &&
                  !e.altKey &&
                  !e.ctrlKey &&
                  !e.metaKey &&
                  !e.shiftKey
                ) {
                  e.preventDefault();
                  surface.current?.focus();
                }
              }}
            />
            {t("whiteboard.textHint")}
          </label>
        )}
      </div>
      <p id={helpId} className="px-3 pb-2 text-xs text-muted-foreground">
        {t("whiteboard.keys")}
      </p>
      {focused && (
        <output className="sr-only" aria-live="polite">
          X {cursor.x}, Y {cursor.y}
        </output>
      )}
      {marksList}
      {unsent && (
        <div className="flex flex-wrap gap-2 px-3">
          <Button
            size="sm"
            data-testid="retry-mark"
            onClick={() => submitDrawing(unsent)}
          >
            {t("common.retry")}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              onUnsentStroke?.(null);
              setFailed(false);
            }}
          >
            {t("whiteboard.discard")}
          </Button>
        </div>
      )}
      {failed && (
        <p role="alert" className="px-3 py-1 text-sm text-destructive">
          {unsent &&
            objects.filter((o) => o.author === local).length >=
              WHITEBOARD_AUTHOR_LIMIT &&
            t("whiteboard.full") + " "}
          {t(
            unsent
              ? "whiteboard.unsentStroke"
              : objects.filter((o) => o.author === local).length >=
                  WHITEBOARD_AUTHOR_LIMIT
                ? "whiteboard.full"
                : "whiteboard.commitError",
          )}
        </p>
      )}
    </>
  );
}
