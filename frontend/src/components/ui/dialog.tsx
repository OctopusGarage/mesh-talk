import * as React from "react";
import * as DialogPrimitive from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { isFindShortcut } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { PANE_OVERSCROLL } from "@/lib/desktopScroll";
import { preserveNewerFocusOnClose } from "./focus-restoration";

const Dialog = DialogPrimitive.Root;
const DialogTrigger = DialogPrimitive.Trigger;
const DialogPortal = DialogPrimitive.Portal;

const DialogOverlay = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Overlay>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Overlay>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Overlay
    ref={ref}
    className={cn(
      "fixed inset-0 z-50 bg-black/35 dark:bg-black/55 duration-150 data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0",
      className,
    )}
    {...props}
  />
));
DialogOverlay.displayName = DialogPrimitive.Overlay.displayName;

// Async collections reserve the same viewport from module load through settled results.
// Keep short dialogs intrinsic and allow scrolling at small window sizes.
const dialogFrames = {
  compact: "max-w-sm h-[min(22rem,85dvh)]",
  panel: "max-w-md h-[min(38rem,85dvh)]",
  list: "max-w-lg h-[min(32rem,85dvh)]",
  form: "max-w-lg h-[min(42rem,85dvh)]",
  reader: "max-w-xl h-[min(48rem,88dvh)]",
  browser: "max-w-2xl h-[min(42rem,85dvh)]",
  wide: "max-w-3xl h-[min(42rem,85dvh)]",
  workspace: "max-w-3xl h-[min(48rem,90dvh)]",
  report: "max-w-[min(50rem,calc(100vw-2rem))] h-[min(44rem,88dvh)]",
};
export type DialogFrame = keyof typeof dialogFrames;

const DialogContent = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content> & {
    frame?: DialogFrame;
    closeDisabled?: boolean;
  }
>(
  (
    {
      className,
      frame,
      closeDisabled,
      children,
      onCloseAutoFocus,
      onKeyDown,
      onEscapeKeyDown,
      ...props
    },
    ref,
  ) => {
    const { t } = useTranslation();
    return (
      <DialogPortal>
        <DialogOverlay />
        <DialogPrimitive.Content
          ref={ref}
          className={cn(
            `dialog-surface fixed left-1/2 top-1/2 z-50 grid grid-cols-[minmax(0,1fr)] max-h-[calc(100vh-2rem)] w-[calc(100vw-2rem)] max-w-md [translate:-50%_-50%] gap-4 overflow-y-auto ${PANE_OVERSCROLL} [scrollbar-gutter:stable] rounded-xl border bg-popover p-5 shadow-elevation-lg duration-150 data-[state=open]:animate-in data-[state=closed]:animate-out data-[state=closed]:fade-out-0 data-[state=open]:fade-in-0`,
            frame && "content-start",
            frame && dialogFrames[frame],
            className,
          )}
          {...props}
          onEscapeKeyDown={(event) => {
            if (event.isComposing || event.keyCode === 229) {
              event.preventDefault();
              return;
            }
            onEscapeKeyDown?.(event);
          }}
          onKeyDown={(event) => {
            onKeyDown?.(event);
            if (
              event.defaultPrevented ||
              !isFindShortcut(event.nativeEvent) ||
              !(event.target instanceof Element) ||
              event.target.closest('[role="dialog"]') !== event.currentTarget ||
              event.target.closest("[data-shortcut-recording]")
            )
              return;
            // Search the active panel only. Nested dialogs and shortcut editors own their keys.
            const fields =
              event.currentTarget.querySelectorAll<HTMLInputElement>(
                'input[type="search"], input[role="combobox"][aria-autocomplete="list"]',
              );
            const target = Array.from(fields).find(
              (field) =>
                !field.disabled &&
                field.getClientRects().length &&
                field.closest('[role="dialog"]') === event.currentTarget,
            );
            if (!target) return;
            event.preventDefault();
            target.focus();
            target.select();
          }}
          onCloseAutoFocus={(event) => {
            onCloseAutoFocus?.(event);
            preserveNewerFocusOnClose(event);
          }}
        >
          {children}
          <DialogPrimitive.Close
            disabled={closeDisabled}
            className="disabled:opacity-50 disabled:cursor-not-allowed group/close absolute right-1 top-1 flex h-11 w-11 items-center justify-center rounded-full text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          >
            <span className="grid size-7 place-items-center rounded-full bg-muted/75 transition-colors duration-100 group-hover/close:bg-accent group-active/close:bg-border">
              <X className="h-4 w-4" />
            </span>
            <span className="sr-only">{t("common.close")}</span>
          </DialogPrimitive.Close>
        </DialogPrimitive.Content>
      </DialogPortal>
    );
  },
);
DialogContent.displayName = DialogPrimitive.Content.displayName;

function DialogHeader({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>) {
  return (
    <div
      className={cn("flex flex-col gap-1.5 pr-8 text-left", className)}
      {...props}
    />
  );
}

const DialogTitle = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Title>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Title
    ref={ref}
    className={cn(
      "[overflow-wrap:anywhere] font-display text-lg font-semibold leading-6 tracking-tight",
      className,
    )}
    {...props}
  />
));
DialogTitle.displayName = DialogPrimitive.Title.displayName;

const DialogDescription = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Description>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Description>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Description
    ref={ref}
    className={cn(
      "min-w-0 [overflow-wrap:anywhere] text-sm leading-5 text-muted-foreground",
      className,
    )}
    {...props}
  />
));
DialogDescription.displayName = DialogPrimitive.Description.displayName;

export {
  Dialog,
  DialogTrigger,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
};
