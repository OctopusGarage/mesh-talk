import { useEffect, useState } from "react";
import { ArrowDownToLine, RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Popover,
  PopoverTrigger,
  PopoverContent,
} from "@/components/ui/popover";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { UpdatePanel } from "./UpdatePanel";
import { Button } from "@/components/ui/button";
import { isTauri } from "@/lib/platform";
import { useUpdates } from "@/store/updates";
import { assertNoActiveWork } from "@/store/updateRestart";

function canPrepare() {
  const connection = (
    navigator as Navigator & {
      connection?: { saveData?: boolean; type?: string };
    }
  ).connection;
  if (
    !navigator.onLine ||
    connection?.saveData ||
    connection?.type === "cellular"
  )
    return false;
  try {
    assertNoActiveWork();
    return true;
  } catch {
    return false;
  }
}

export function UpdateIndicator() {
  const { t } = useTranslation();
  const appName = useAppDisplayName();
  const [open, setOpen] = useState(false);
  const { mode, phase, progress, release, download } = useUpdates();
  useEffect(() => {
    if (isTauri() && !useUpdates.getState().mode)
      void useUpdates.getState().setMode(null);
  }, []);
  useEffect(() => {
    if (!mode || mode === "manual") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function run() {
      const state = useUpdates.getState();
      if (
        canPrepare() &&
        !state.modePending &&
        !state.channelPending &&
        (state.phase === "idle" ||
          (state.phase === "ready" && !state.release?.is_newer))
      ) {
        await state.check();
        const current = useUpdates.getState();
        if (
          active &&
          current.mode === "download" &&
          !current.modePending &&
          current.release?.automatic_install &&
          canPrepare()
        )
          await current.startDownload();
      }
      if (active) timer = setTimeout(run, 3600000);
    }
    timer = setTimeout(run, 15000);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [mode]);

  if (!open && (!release?.is_newer || !release.package_name)) return null;
  const ready = download?.installable;
  const label =
    phase === "installing"
      ? t("about.updates.installing")
      : phase === "restarting"
        ? t("about.updates.restarting", { appName })
        : ready
          ? t("about.updates.readyToRestart")
          : phase === "downloading"
            ? progress?.total
              ? `${Math.floor((100 * progress.downloaded) / progress.total)}%`
              : t("about.updates.preparing")
            : release?.is_newer
              ? t("about.updates.available", {
                  version: release.latest_version,
                })
              : t("about.updates.title");
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          className="relative text-primary"
          title={label}
          aria-label={label}
          data-testid="sidebar-update"
        >
          {ready ? (
            <RefreshCw className="size-4" />
          ) : (
            <ArrowDownToLine className="size-4" />
          )}
          {phase === "downloading" && !!progress?.total ? (
            <progress
              aria-hidden
              className="absolute bottom-0 h-1 w-6 accent-primary"
              max={progress.total}
              value={progress.downloaded}
            />
          ) : (
            <span className="absolute right-1 top-1 size-1.5 rounded-full bg-primary" />
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        side="top"
        align="start"
        className="max-h-[min(70vh,var(--radix-popover-content-available-height))] w-[min(24rem,90vw)] overflow-y-auto p-0"
      >
        <UpdatePanel compact />
      </PopoverContent>
    </Popover>
  );
}
