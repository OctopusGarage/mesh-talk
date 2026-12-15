import * as Tooltip from "@radix-ui/react-tooltip";
import type { ReactElement, ReactNode } from "react";

/** The trigger keeps its own accessible name and keyboard behavior. */
export function ControlHint({
  children,
  content,
  side = "top",
}: {
  children: ReactElement;
  content: ReactNode;
  side?: "top" | "right";
}) {
  return (
    <Tooltip.Provider delayDuration={350} disableHoverableContent>
      <Tooltip.Root>
        <Tooltip.Trigger asChild>{children}</Tooltip.Trigger>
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
