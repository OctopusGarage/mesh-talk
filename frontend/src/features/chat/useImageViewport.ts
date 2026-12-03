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
  closeRef: RefObject<HTMLButtonElement | null>,
  closeLightbox: () => void,
) {
  const stageRef = useRef<HTMLDivElement>(null);
  const backdropPointerDown = useRef(false);
  const viewRef = useRef({ scale: 1, x: 0, y: 0 });
  const [view, setView] = useState(viewRef.current);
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
    [stageRef, updateView],
  );
  useEffect(() => {
    if (!active) return;
    drag.current = null;
    setDragging(false);
    updateView(1);
    closeRef.current?.focus();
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
    resize.observe(stage);
    stage.addEventListener("wheel", wheel, { passive: false });
    return () => {
      resize.disconnect();
      stage.removeEventListener("wheel", wheel);
    };
  }, [active, closeRef, stageRef, zoom, updateView]);
  const stageInput = {
    onDoubleClick: (event: ReactMouseEvent<HTMLDivElement>) => {
      event.stopPropagation();
      zoom(viewRef.current.scale > 1 ? 1 : 2, event.clientX, event.clientY);
    },
    onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => {
      // Portalled action-menu events also bubble through the React stage.
      if (!event.currentTarget.contains(event.target as Node)) return;
      // This surface owns its backdrop gesture; the dialog owns its outer backdrop.
      event.stopPropagation();
      backdropPointerDown.current = event.target === event.currentTarget;
      if (event.button !== 0 || viewRef.current.scale <= 1 || !event.isPrimary)
        return;
      // Native text selection remains available with Option/Alt held.
      if (event.altKey) return;
      event.preventDefault();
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
