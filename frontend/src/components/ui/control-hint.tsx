import * as Tooltip from "@radix-ui/react-tooltip";
import { isRestoringFocus } from "./focus-restoration";
import { useRef, useState, type ReactElement, type ReactNode } from "react";

/** The trigger keeps its own accessible name and keyboard behavior. */
export function ControlHint({
  children,
  content,
  side = "top",
}: {
  children: ReactElement;
  content: ReactNode;
  side?: "top" | "right" | "bottom";
}) {
  const [open, setOpen] = useState(false);
  const tip = useRef<HTMLDivElement>(null);
  return (
    <Tooltip.Provider delayDuration={350} skipDelayDuration={0}>
      <Tooltip.Root open={open} onOpenChange={setOpen}>
        <Tooltip.Trigger
          asChild
          onPointerLeave={(event) => {
            // A single jump beyond both elements may produce no further
            // pointer move for the hover corridor to observe.
            if (!open || !tip.current || event.pointerType === "touch") return;
            const a = event.currentTarget.getBoundingClientRect();
            const b = tip.current.getBoundingClientRect();
            if (
              event.clientX < Math.min(a.left, b.left) - 4 ||
              event.clientX > Math.max(a.right, b.right) + 4 ||
              event.clientY < Math.min(a.top, b.top) - 4 ||
              event.clientY > Math.max(a.bottom, b.bottom) + 4
            )
              setOpen(false);
          }}
          onFocus={(event) => {
            // Cancel only the tooltip's default action. The opener keeps focus.
            if (isRestoringFocus(event.currentTarget.ownerDocument))
              event.preventDefault();
          }}
        >
          {children}
        </Tooltip.Trigger>
        {/* A closed hint must release Radix's Escape handler immediately,
            even if the opening animation hasn't finished. */}
        {open && (
          <Tooltip.Portal>
            <Tooltip.Content
              ref={tip}
              side={side}
              sideOffset={6}
              collisionPadding={8}
              hideWhenDetached
              className="z-[100] max-w-[min(16rem,calc(100vw-1rem))] rounded-lg border bg-popover px-3 py-2 text-xs leading-relaxed text-popover-foreground shadow-elevation-lg [overflow-wrap:anywhere] motion-safe:animate-in motion-safe:fade-in-0 motion-safe:duration-100"
            >
              {content}
            </Tooltip.Content>
          </Tooltip.Portal>
        )}
      </Tooltip.Root>
    </Tooltip.Provider>
  );
}
