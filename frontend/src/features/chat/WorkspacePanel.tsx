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
      onKeyDown={(event) => {
        if (
          event.key !== "Escape" ||
          event.defaultPrevented ||
          event.nativeEvent.isComposing ||
          event.nativeEvent.keyCode === 229 ||
          !event.currentTarget.contains(event.target as Node)
        )
          return;
        props.onEscapeKeyDown?.(event.nativeEvent);
        if (event.nativeEvent.defaultPrevented) event.preventDefault();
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
