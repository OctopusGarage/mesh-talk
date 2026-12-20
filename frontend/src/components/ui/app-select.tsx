import * as Menu from "@radix-ui/react-dropdown-menu";
import { Check } from "lucide-react";
import {
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
} from "react";
import { preserveNewerFocusOnClose } from "./focus-restoration";

function choices(control: HTMLSelectElement) {
  return Array.from(
    control.options,
    ({ value, label, disabled, selected, lang }) => ({
      value,
      label,
      disabled,
      selected,
      lang,
    }),
  );
}

// Keep the real field for labels, form validation, refs and controlled changes.
// Read rendered options only while open, including those supplied by components.
export function AppSelect({
  id,
  ref,
  children,
  value,
  disabled,
  className,
  ...props
}: ComponentProps<"select">) {
  const generated = useId();
  const triggerId = id ?? generated;
  const selected = useRef<HTMLDivElement>(null);
  const control = useRef<HTMLSelectElement>(null);
  useImperativeHandle(ref, () => control.current!, []);
  const [items, setItems] = useState<ReturnType<typeof choices> | null>(null);
  const [expanded, toggle] = useState(false);
  useLayoutEffect(() => {
    const field = control.current;
    if (!expanded || disabled || !field?.options.length) {
      setItems(null);
      toggle(false);
      return;
    }
    setItems(choices(field));
  }, [expanded, children, value, disabled]);

  const open = !!items && !disabled && expanded;
  return (
    <Menu.Root modal={false} open={open} onOpenChange={toggle}>
      <Menu.Trigger
        asChild
        disabled={disabled}
        onPointerDown={(event) => event.preventDefault()}
        onMouseDown={(event) => event.preventDefault()}
        onClick={(event) => {
          event.preventDefault();
          toggle(!open);
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowUp" || event.key === "F4") {
            event.preventDefault();
            toggle(true);
          }
        }}
      >
        <select
          {...props}
          ref={control}
          id={triggerId}
          disabled={disabled}
          value={value}
          className={`app-select ${className ?? ""}`}
        >
          {children}
        </select>
      </Menu.Trigger>
      {open && (
        <Menu.Portal>
          <Menu.Content
            align="start"
            sideOffset={6}
            collisionPadding={8}
            hideWhenDetached
            loop
            aria-labelledby={triggerId}
            onFocusCapture={(event) => {
              // Wait for the parent dialog to release its focus trap.
              if (
                event.target !== event.currentTarget ||
                !selected.current ||
                event.currentTarget.contains(event.relatedTarget)
              )
                return;
              event.stopPropagation();
              selected.current.focus({ preventScroll: true });
              selected.current.scrollIntoView?.({ block: "nearest" });
            }}
            onCloseAutoFocus={preserveNewerFocusOnClose}
            onKeyDown={(event) => event.stopPropagation()}
            onClick={(event) => event.stopPropagation()}
            className="popover-surface z-50 min-w-[min(calc(100vw-1rem),max(10rem,var(--radix-dropdown-menu-trigger-width)))] max-w-[min(28rem,calc(100vw-1rem))] max-h-[min(22rem,var(--radix-dropdown-menu-content-available-height))] overflow-y-auto overscroll-contain rounded-lg border bg-popover p-1.5 text-sm text-popover-foreground shadow-elevation outline-none"
          >
            <Menu.RadioGroup
              value={items.find((item) => item.selected)?.value}
              onValueChange={(next) => {
                const field = control.current;
                if (
                  !field ||
                  field.disabled ||
                  field.value === next ||
                  !Array.from(field.options).some(
                    (option) => option.value === next && !option.disabled,
                  )
                )
                  return;
                field.value = next;
                field.dispatchEvent(new Event("change", { bubbles: true }));
              }}
            >
              {items.map((item) => (
                <Menu.RadioItem
                  ref={item.selected && !item.disabled ? selected : undefined}
                  key={item.value}
                  value={item.value}
                  disabled={item.disabled}
                  lang={item.lang || undefined}
                  textValue={item.label}
                  className="group flex min-h-9 cursor-default items-center gap-2 rounded-md px-2 py-1.5 outline-none data-[highlighted]:bg-accent data-[highlighted]:text-accent-foreground data-[disabled]:opacity-50 [@media(hover:none)]:min-h-11"
                >
                  <span className="grid size-4 shrink-0 place-items-center rounded-sm group-focus-visible:outline-2 group-focus-visible:outline-ring">
                    <Menu.ItemIndicator>
                      <Check className="size-4" aria-hidden />
                    </Menu.ItemIndicator>
                  </span>
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    {item.label}
                  </span>
                </Menu.RadioItem>
              ))}
            </Menu.RadioGroup>
          </Menu.Content>
        </Menu.Portal>
      )}
    </Menu.Root>
  );
}
