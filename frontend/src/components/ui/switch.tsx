import { cn } from "@/lib/utils";

interface SwitchProps {
  ref?: React.Ref<HTMLButtonElement>;
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  disabled?: boolean;
  id?: string;
  "aria-label"?: string;
  "aria-description"?: string;
}

/**
 * A minimal toggle switch (no @radix-ui/react-switch dep). Controlled: the parent
 * owns `checked` and reacts to `onCheckedChange`.
 */
export function Switch({
  checked,
  onCheckedChange,
  disabled,
  id,
  ...rest
}: SwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      id={id}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onCheckedChange(!checked)}
      className={cn(
        "group/switch inline-flex h-9 w-10 shrink-0 cursor-pointer items-center justify-center rounded-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11",
        "disabled:cursor-not-allowed disabled:opacity-50",
      )}
      {...rest}
    >
      <span
        className={cn(
          "pointer-events-none relative flex h-5 w-9 items-center rounded-full transition-[background-color,box-shadow] duration-100 group-active/switch:ring-4 group-active/switch:ring-ring/15 group-disabled/switch:ring-0",
          checked ? "bg-primary" : "bg-muted-foreground/55",
        )}
      >
        <span
          className={cn(
            "block h-4 w-4 rounded-full bg-background shadow transition-transform duration-150 ease-out",
            checked ? "translate-x-[18px]" : "translate-x-0.5",
          )}
        />
      </span>
    </button>
  );
}
