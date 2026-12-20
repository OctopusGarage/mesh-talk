import type { ComponentProps } from "react";
import { cn } from "@/lib/utils";

/** Keep native Enter, Space and toggle events, including controlled details. */
export function DisclosureSummary({
  className,
  onKeyDown,
  ...props
}: ComponentProps<"summary">) {
  return (
    <summary
      {...props}
      className={cn("disclosure-summary rounded-md", className)}
      onKeyDown={(event) => {
        onKeyDown?.(event);
        if (
          event.defaultPrevented ||
          event.target !== event.currentTarget ||
          event.altKey ||
          event.ctrlKey ||
          event.metaKey ||
          event.shiftKey ||
          event.nativeEvent.isComposing ||
          event.keyCode === 229 ||
          (event.key !== "ArrowRight" && event.key !== "ArrowLeft")
        )
          return;
        const details = event.currentTarget.parentElement;
        if (!(details instanceof HTMLDetailsElement)) return;
        event.preventDefault();
        event.stopPropagation();
        const expand =
          (event.key === "ArrowRight") !==
          event.currentTarget.matches(":dir(rtl)");
        if (!event.repeat && details.open !== expand)
          event.currentTarget.click();
      }}
    />
  );
}
