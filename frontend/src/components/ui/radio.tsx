import type { ComponentProps } from "react";

/** WebKit can activate a label without focusing its radio. Keep subsequent
 * arrow keys in the activated group and leave selection to the browser. */
export function Radio({
  onClick,
  ...props
}: Omit<ComponentProps<"input">, "type">) {
  return (
    <input
      {...props}
      type="radio"
      onClick={(event) => {
        onClick?.(event);
        if (!event.defaultPrevented)
          event.currentTarget.focus({ preventScroll: true });
      }}
    />
  );
}
