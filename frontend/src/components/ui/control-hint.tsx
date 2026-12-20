import * as Tooltip from "@radix-ui/react-tooltip";
import { isRestoringFocus } from "./focus-restoration";
import type { ReactElement, ReactNode } from "react";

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
  return (
    <Tooltip.Provider
      delayDuration={350}
      skipDelayDuration={0}
      disableHoverableContent
    >
      <Tooltip.Root>
        <Tooltip.Trigger
          asChild
          onFocus={(event) => {
            // Cancel only the tooltip's default action. The opener keeps focus.
            if (isRestoringFocus(event.currentTarget.ownerDocument))
              event.preventDefault();
          }}
        >
          {children}
        </Tooltip.Trigger>
        <Tooltip.Portal>
          <Tooltip.Content
            side={side}
            sideOffset={6}
            collisionPadding={8}
            hideWhenDetached
            className="z-[100] max-w-[min(16rem,calc(100vw-1rem))] rounded-lg border bg-popover px-3 py-2 text-xs leading-relaxed text-popover-foreground shadow-elevation-lg [overflow-wrap:anywhere] motion-safe:animate-in motion-safe:fade-in-0 motion-safe:duration-100"
          >
            {content}
          </Tooltip.Content>
        </Tooltip.Portal>
      </Tooltip.Root>
    </Tooltip.Provider>
  );
}
