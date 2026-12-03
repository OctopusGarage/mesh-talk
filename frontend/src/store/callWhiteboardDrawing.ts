export const WHITEBOARD_WIDTH = 1600;
export const WHITEBOARD_HEIGHT = 900;
export const WHITEBOARD_MAX_POINTS = 256;
export const WHITEBOARD_MAX_TEXT = 256;
export const WHITEBOARD_AUTHOR_LIMIT = 128;

export interface WhiteboardPoint {
  x: number;
  y: number;
}
export type WhiteboardAuthor = "caller" | "callee";
export interface WhiteboardDrawing {
  kind: "pen" | "arrow" | "text";
  points: WhiteboardPoint[];
  color: string;
  width: number;
  text?: string;
}
export interface WhiteboardObject extends WhiteboardDrawing {
  id: string;
  author: WhiteboardAuthor;
  order: number;
}

function coordinate(value: unknown, max: number): value is number {
  return typeof value === "number" && value >= 0 && value <= max;
}

// Board text is serialized as XML when the user exports an SVG-backed PNG.
const svgText = /^[\t\n\r\u0020-\ud7ff\ue000-\ufffd\u{10000}-\u{10ffff}]+$/u;

/** Copy only canonical fields; arbitrary remote metadata is never retained. */
export function parseDrawing(value: unknown): WhiteboardDrawing | null {
  if (!value || typeof value !== "object") return null;
  const { kind, color, width, points, text } =
    value as Partial<WhiteboardDrawing>;
  if (kind !== "pen" && kind !== "arrow" && kind !== "text") return null;
  if (
    typeof color !== "string" ||
    !/^#[0-9a-f]{6}$/i.test(color) ||
    !coordinate(width, 32) ||
    width < 1 ||
    !Array.isArray(points)
  )
    return null;
  if (
    kind === "text" &&
    (typeof text !== "string" ||
      text.length > WHITEBOARD_MAX_TEXT ||
      !text.trim() ||
      !svgText.test(text))
  )
    return null;
  if (
    kind === "pen"
      ? points.length < 1 || points.length > WHITEBOARD_MAX_POINTS
      : points.length !== (kind === "text" ? 1 : 2)
  )
    return null;
  const copy: WhiteboardPoint[] = [];
  for (const p of points) {
    if (
      !p ||
      !coordinate(p.x, WHITEBOARD_WIDTH) ||
      !coordinate(p.y, WHITEBOARD_HEIGHT)
    )
      return null;
    copy.push({ x: p.x, y: p.y });
  }
  return {
    kind,
    color,
    width,
    points: copy,
    ...(kind === "text" ? { text } : {}),
  };
}
