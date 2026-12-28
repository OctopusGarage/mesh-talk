import { useRef, useState, type PointerEvent } from "react";

// Native file dropping owns HTML drag events in the WebView. Capture the
// pointer on the stable panel so the source can unmount while changing pages.
export function useStickerDrag(
  move: (id: string, target: string) => void,
  go: (page: number) => void,
) {
  const drag = useRef<
    | {
        id: string;
        x: number;
        y: number;
        pointer: number;
        active: boolean;
        page?: number;
      }
    | undefined
  >(undefined);
  const [target, highlight] = useState("");
  const skip = useRef(false);
  function clear() {
    drag.current = undefined;
    highlight("");
  }
  function over(e: PointerEvent<HTMLDivElement>) {
    const element = document
      .elementFromPoint(e.clientX, e.clientY)
      ?.closest<HTMLElement>("[data-sticker-hash],[data-sticker-page]");
    return element && e.currentTarget.contains(element)
      ? element.dataset
      : undefined;
  }
  const handlers = {
    onPointerDown(e: PointerEvent<HTMLDivElement>) {
      if (!e.isPrimary || e.button !== 0) return;
      skip.current = false;
      const id = (e.target as Element).closest<HTMLElement>(
        "[data-sticker-hash]",
      )?.dataset.stickerHash;
      if (id)
        drag.current = {
          id,
          x: e.clientX,
          y: e.clientY,
          pointer: e.pointerId,
          active: false,
        };
    },
    onPointerMove(e: PointerEvent<HTMLDivElement>) {
      const d = drag.current;
      if (!d || d.pointer !== e.pointerId || !(e.buttons & 1)) return;
      if (!d.active) {
        if (Math.hypot(e.clientX - d.x, e.clientY - d.y) < 6) return;
        d.active = true;
        e.currentTarget.setPointerCapture(e.pointerId);
      }
      const data = over(e);
      if (data?.stickerPage !== undefined) {
        if (d.page === undefined) {
          d.page = Number(data.stickerPage);
          go(d.page);
        }
      } else d.page = undefined;
      highlight(data?.stickerHash ?? "");
    },
    onPointerUp(e: PointerEvent<HTMLDivElement>) {
      const d = drag.current;
      if (!d || d.pointer !== e.pointerId) return;
      clear();
      if (!d.active) return;
      skip.current = true;
      const hash = over(e)?.stickerHash;
      if (hash && hash !== d.id) move(d.id, hash);
    },
    onPointerCancel: clear,
    onLostPointerCapture: clear,
    onClickCapture(e: React.MouseEvent<HTMLDivElement>) {
      if (skip.current && e.detail) {
        skip.current = false;
        e.preventDefault();
        e.stopPropagation();
      }
    },
  };
  return { handlers, target };
}
