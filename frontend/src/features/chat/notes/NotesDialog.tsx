import { useState } from "react";
import { NotebookPen } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useChat } from "@/store/chat";
import type { AccountInfo } from "@/lib/types";
import { deferredView } from "../deferredView";
const Contents = deferredView(
  async () => (await import("./NotesContents")).default,
  "workspace",
  "trigger",
);
export function NotesDialog({
  owner,
  accounts,
}: {
  owner: string;
  accounts: AccountInfo[];
}) {
  const { t } = useTranslation();
  const [open, show] = useState(false);
  const [dirty, lock] = useState(false);
  const account = useChat((s) => s.myAccountId);
  const device = useChat((s) => s.myId);
  const ready = useChat((s) => s.ready);
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (next || !dirty) show(next);
      }}
    >
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          disabled={!ready || !account || !device}
          size="icon"
          aria-label={t("notes.title")}
          className="group/notes relative"
          data-testid="open-private-notes"
          {...Contents.intent}
        >
          <NotebookPen className="h-4 w-4" />
          <span
            aria-hidden="true"
            className="pointer-events-none absolute top-full z-20 hidden rounded-md border bg-popover px-2 py-1 text-xs text-popover-foreground shadow-md group-hover/notes:block group-focus-visible/notes:block"
          >
            {t("notes.title")}
          </span>
        </Button>
      </DialogTrigger>
      {open && account && device && (
        <Contents
          owner={owner}
          account={account}
          device={device}
          accounts={accounts}
          lock={lock}
          locked={dirty}
          cancelLoad={() => show(false)}
        />
      )}
    </Dialog>
  );
}
