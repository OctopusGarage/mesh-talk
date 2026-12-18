import { createContext, useContext, type ComponentProps } from "react";
import { DialogContent } from "@/components/ui/dialog";

const InWorkspace = createContext(false);
export const WorkspaceProvider = InWorkspace.Provider;

// Only the outer surface changes. Confirmations and pickers retain their modal semantics.
export function WorkspacePanel(
  props: ComponentProps<typeof DialogContent> & { "data-testid"?: string },
) {
  if (!useContext(InWorkspace)) return <DialogContent {...props} />;
  return (
    <section
      data-workspace-panel=""
      tabIndex={-1}
      onKeyDown={(event) => {
        if (
          event.key !== "Escape" ||
          (event.defaultPrevented && event.target !== event.currentTarget) ||
          event.nativeEvent.isComposing ||
          event.nativeEvent.keyCode === 229 ||
          !event.currentTarget.contains(event.target as Node)
        )
          return;
        // A retiring rail hint can already have consumed the native event in
        // capture. Give the panel its own cancellation decision on fallback focus.
        const dismissal = event.defaultPrevented
          ? new KeyboardEvent("keydown", { key: "Escape", cancelable: true })
          : event.nativeEvent;
        props.onEscapeKeyDown?.(dismissal);
        if (dismissal.defaultPrevented) {
          event.preventDefault();
          event.stopPropagation();
        }
      }}
      data-testid={props["data-testid"]}
      className={
        "flex min-w-0 min-h-0 flex-1 flex-col overflow-hidden " +
        (props.frame === "wide" ? "gap-4 p-5 " : "") +
        props.className
      }
    >
      {props.children}
    </section>
  );
}
