import {
  memo,
  useEffect,
  useRef,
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
  WHITEBOARD_MAX_TEXT,
  type WhiteboardDrawing,
  type WhiteboardPoint,
} from "@/store/callWhiteboard";

const viewBox = `0 0 ${WHITEBOARD_WIDTH} ${WHITEBOARD_HEIGHT}`;
const tools = { pen: Pen, arrow: ArrowUpRight, text: Type } as const;
type Tool = keyof typeof tools;

const Mark = memo(function Mark({ drawing }: { drawing: WhiteboardDrawing }) {
  const { points, color, width, kind } = drawing;
  const [a, b] = points;
  if (!a) return null;
  if (kind === "text")
    return (
      <text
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
}: {
  svgRef?: RefObject<SVGSVGElement | null>;
}) {
  const { t } = useTranslation();
  const objects = useCallWhiteboard((s) => s.objects);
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
          data-kind={o.kind}
          data-author={o.author}
        >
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
  svgRef,
}: {
  svgRef: RefObject<SVGSVGElement | null>;
}) {
  const { t } = useTranslation();
  const [tool, setTool] = useState<Tool>("pen");
  const [color, setColor] = useState(() =>
    useCallWhiteboard.getState().localAuthor === "caller"
      ? "#1e4d99"
      : "#913557",
  );
  const [label, setLabel] = useState("");
  const [failed, setFailed] = useState(false);
  const [draft, setDraft] = useState<WhiteboardDrawing | null>(null);
  const drag = useRef<{ id: number; drawing: WhiteboardDrawing } | null>(null);
  const frame = useRef<number | null>(null);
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

  const start = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0 || drag.current) return;
    const p = position(event);
    if (!p) return;
    if (tool === "text") {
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
      return;
    }
    const drawing = {
      kind: tool,
      color,
      width: 5,
      points: tool === "arrow" ? [p, p] : [p],
    };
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
    const gesture = drag.current;
    if (!gesture || gesture.id !== event.pointerId) return;
    drag.current = null;
    if (frame.current !== null) cancelAnimationFrame(frame.current);
    frame.current = null;
    setDraft(null);
    const board = useCallWhiteboard.getState();
    board.preview(null);
    const p = position(event);
    if (commit && p) setFailed(!board.commit(extend(gesture.drawing, p)));
  };

  return (
    <>
      <div
        className="relative touch-none select-none cursor-crosshair"
        onPointerDown={start}
        onPointerMove={move}
        onPointerUp={(e) => finish(e, true)}
        onPointerCancel={(e) => finish(e, false)}
        onLostPointerCapture={(e) => finish(e, false)}
      >
        <CallWhiteboardPicture svgRef={svgRef} />
        {(remote || draft) && (
          <svg
            aria-hidden="true"
            viewBox={viewBox}
            className="pointer-events-none absolute inset-0 h-full w-full"
            opacity={0.65}
          >
            {remote && <Mark drawing={remote} />}
            {draft && <Mark drawing={draft} />}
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
              size="icon"
              variant={kind === tool ? "secondary" : "ghost"}
              aria-label={t(`whiteboard.${kind}`)}
              title={t(`whiteboard.${kind}`)}
              aria-pressed={kind === tool}
              onClick={() => setTool(kind)}
            >
              <Icon />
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
            />
            {t("whiteboard.textHint")}
          </label>
        )}
      </div>
      {failed && (
        <p role="alert" className="px-3 py-1 text-sm text-destructive">
          {t("whiteboard.commitError")}
        </p>
      )}
    </>
  );
}
