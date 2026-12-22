import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";

export function useImageViewport(
  active: boolean,
  imageRef: RefObject<HTMLImageElement | null>,
  closeLightbox: () => void,
  flight: RefObject<Animation | null>,
) {
  const stageRef = useRef<HTMLDivElement>(null);
  const backdropPointerDown = useRef(false);
  const viewRef = useRef({ scale: 1, x: 0, y: 0 });
  const [view, setView] = useState(viewRef.current);
  const spaceHeld = useRef(false);
  const panConsumedSpace = useRef(false);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const [dragging, setDragging] = useState(false);
  const updateView = useCallback(
    (scale: number, x = 0, y = 0) => {
      const stage = stageRef.current;
      const image = imageRef.current;
      scale = Math.max(1, Math.min(8, scale));
      const limitX = Math.max(
        0,
        ((image?.offsetWidth ?? 0) * scale - (stage?.clientWidth ?? 0)) / 2,
      );
      const limitY = Math.max(
        0,
        ((image?.offsetHeight ?? 0) * scale - (stage?.clientHeight ?? 0)) / 2,
      );
      const nextX = Math.max(-limitX, Math.min(limitX, x));
      const nextY = Math.max(-limitY, Math.min(limitY, y));
      const current = viewRef.current;
      if (current.scale === scale && current.x === nextX && current.y === nextY)
        return;
      const next = { scale, x: nextX, y: nextY };
      viewRef.current = next;
      setView(next);
    },
    [stageRef, imageRef],
  );
  const zoom = useCallback(
    (scale: number, clientX?: number, clientY?: number) => {
      if (flight.current?.playState === "running") flight.current.cancel();
      const bounds = stageRef.current?.getBoundingClientRect();
      const current = viewRef.current;
      const next = Math.max(1, Math.min(8, scale));
      const ratio = next / current.scale;
      const x =
        bounds && clientX !== undefined
          ? clientX - bounds.left - bounds.width / 2
          : 0;
      const y =
        bounds && clientY !== undefined
          ? clientY - bounds.top - bounds.height / 2
          : 0;
      updateView(
        next,
        x - (x - current.x) * ratio,
        y - (y - current.y) * ratio,
      );
    },
    [stageRef, updateView, flight],
  );
  useEffect(() => {
    // Clear the old view while closed so the next layout pass measures a fitted image.
    if (!active) {
      updateView(1);
      return;
    }
    drag.current = null;
    setDragging(false);
    updateView(1);
    const stage = stageRef.current;
    if (!stage) return;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const delta =
        event.deltaY *
        (event.deltaMode === 1
          ? 16
          : event.deltaMode === 2
            ? stage.clientHeight
            : 1);
      zoom(
        viewRef.current.scale *
          Math.exp(-Math.max(-100, Math.min(100, delta)) * 0.002),
        event.clientX,
        event.clientY,
      );
    };
    const resize = new ResizeObserver(() => {
      const current = viewRef.current;
      updateView(current.scale, current.x, current.y);
    });
    const space = (event: KeyboardEvent) => {
      if (event.code !== "Space") return;
      if (
        event.type === "keydown" &&
        event.target instanceof Element &&
        event.target.closest("textarea,input,a,[role=menuitem]")
      )
        return;
      if (event.type === "keyup" && !spaceHeld.current) return;
      if (
        event.type === "keydown" &&
        (!stage.matches(":hover") ||
          viewRef.current.scale <= 1 ||
          !stage.querySelector("[data-image-text]"))
      )
        return;
      // Preserve ordinary keyboard button activation. Once a drag starts,
      // focus belongs to the stage and Space release must not click a button.
      if (
        panConsumedSpace.current ||
        !(event.target instanceof Element && event.target.closest("button"))
      )
        event.preventDefault();
      spaceHeld.current = event.type === "keydown";
      if (!spaceHeld.current) panConsumedSpace.current = false;
    };
    const release = () => {
      spaceHeld.current = false;
      panConsumedSpace.current = false;
    };
    document.addEventListener("keydown", space, true);
    document.addEventListener("keyup", space, true);
    window.addEventListener("blur", release);
    resize.observe(stage);
    stage.addEventListener("wheel", wheel, { passive: false });
    return () => {
      release();
      document.removeEventListener("keydown", space, true);
      document.removeEventListener("keyup", space, true);
      window.removeEventListener("blur", release);
      resize.disconnect();
      stage.removeEventListener("wheel", wheel);
    };
  }, [active, stageRef, zoom, updateView]);
  const stageInput = {
    onDoubleClick: (event: ReactMouseEvent<HTMLDivElement>) => {
      event.stopPropagation();
      if ((event.target as Element).closest("[data-image-text]")) return;
      zoom(viewRef.current.scale > 1 ? 1 : 2, event.clientX, event.clientY);
    },
    onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => {
      // Portalled action-menu events also bubble through the React stage.
      if (!event.currentTarget.contains(event.target as Node)) return;
      // This surface owns its backdrop gesture; the dialog owns its outer backdrop.
      event.stopPropagation();
      backdropPointerDown.current = event.target === event.currentTarget;
      if (
        event.altKey ||
        event.button !== 0 ||
        viewRef.current.scale <= 1 ||
        !event.isPrimary
      )
        return;
      if (
        !spaceHeld.current &&
        (event.target as Element).closest("[data-image-text]")
      )
        return;
      event.preventDefault();
      if (spaceHeld.current) {
        panConsumedSpace.current = true;
        event.currentTarget.focus({ preventScroll: true });
      }
      event.currentTarget.setPointerCapture(event.pointerId);
      drag.current = {
        id: event.pointerId,
        x: event.clientX,
        y: event.clientY,
      };
      setDragging(true);
    },
    onPointerMove: (event: ReactPointerEvent<HTMLDivElement>) => {
      const start = drag.current;
      if (!start || start.id !== event.pointerId) return;
      const current = viewRef.current;
      updateView(
        current.scale,
        current.x + event.clientX - start.x,
        current.y + event.clientY - start.y,
      );
      drag.current = {
        id: start.id,
        x: event.clientX,
        y: event.clientY,
      };
    },
    onPointerUp: (event: ReactPointerEvent<HTMLDivElement>) => {
      drag.current = null;
      setDragging(false);
      if (event.currentTarget.hasPointerCapture(event.pointerId))
        event.currentTarget.releasePointerCapture(event.pointerId);
    },
    onPointerCancel: () => {
      drag.current = null;
      setDragging(false);
    },
    onLostPointerCapture: () => {
      drag.current = null;
      setDragging(false);
    },
    onClick: (event: ReactMouseEvent<HTMLDivElement>) => {
      if (event.target !== event.currentTarget || viewRef.current.scale > 1)
        event.stopPropagation();
      else if (backdropPointerDown.current) closeLightbox();
    },
  };
  return {
    stageRef,
    view,
    dragging,
    pan: (dx: number, dy: number) => {
      const v = viewRef.current;
      updateView(v.scale, v.x + dx, v.y + dy);
    },
    reset: () => updateView(1),
    zoomBy: (factor: number) => zoom(viewRef.current.scale * factor),
    stageInput,
    backdropInput: {
      onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => {
        backdropPointerDown.current = event.target === event.currentTarget;
      },
      onClick: (event: ReactMouseEvent<HTMLDivElement>) => {
        // A selection drag that ends outside the image must not dismiss it.
        if (event.target === event.currentTarget && backdropPointerDown.current)
          closeLightbox();
      },
    },
  };
}
