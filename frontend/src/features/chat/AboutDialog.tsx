import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowLeft, Code2, ExternalLink, Info } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { Logo } from "@/components/Logo";
import { obs } from "@/lib/api";
import { LegalNotices } from "./LegalNotices";
import { UpdatePanel } from "./UpdatePanel";

const REPO_URL = "https://github.com/OctopusGarage/mesh-talk";

/** A minimal About surface: app name + version, one-line description, source/license
 * links, and a shortcut into the Diagnostics dialog. Version comes from `env_info`. */
export function AboutDialog({
  menuItem = false,
  open: controlledOpen,
  onOpenChange,
  onCloseAutoFocus,
  hideTrigger = false,
}: {
  menuItem?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onCloseAutoFocus?: (event: Event) => void;
  hideTrigger?: boolean;
}) {
  const { t } = useTranslation();
  const [localOpen, setLocalOpen] = useState(false);
  const open = controlledOpen ?? localOpen;
  const setOpen = onOpenChange ?? setLocalOpen;
  const [version, setVersion] = useState<string | null>();

  useEffect(() => {
    if (!open) return;
    let active = true;
    void obs.envInfo().then(
      (e) => {
        if (active) setVersion(e.app_version);
      },
      () => {
        if (active) setVersion(null);
      },
    );
    return () => {
      active = false;
    };
  }, [open]);

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {!hideTrigger && (
        <DialogTrigger asChild>
          <Button
            variant="ghost"
            size={menuItem ? "sm" : "icon"}
            className={
              menuItem ? "w-full justify-start gap-2.5 px-2" : undefined
            }
            data-testid="sidebar-action-about"
            title={t("about.title")}
          >
            <Info className="h-4 w-4" />
            {menuItem && <span>{t("about.title")}</span>}
          </Button>
        </DialogTrigger>
      )}
      <DialogContent
        onCloseAutoFocus={onCloseAutoFocus}
        className="max-w-lg"
        data-testid="about-dialog"
      >
        <AboutPages version={version} />
      </DialogContent>
    </Dialog>
  );
}

function AboutPages({ version }: { version: string | null | undefined }) {
  const displayName = useAppDisplayName();
  const { t } = useTranslation();
  const [sourceError, setSourceError] = useState(false);
  const [notices, setNotices] = useState(false);
  const link = useRef<HTMLButtonElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const visited = useRef(false);
  useLayoutEffect(() => {
    if (notices) {
      visited.current = true;
      back.current?.focus();
    } else if (visited.current) {
      link.current?.focus();
    }
  }, [notices]);
  if (notices)
    return (
      <>
        <DialogHeader>
          <button
            type="button"
            ref={back}
            onClick={() => setNotices(false)}
            className="mb-2 inline-flex items-center gap-1 self-start rounded-sm py-1 text-xs text-muted-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          >
            <ArrowLeft className="size-3" /> {t("about.title")}
          </button>
          <DialogTitle>{t("about.license")}</DialogTitle>
          <DialogDescription className="sr-only">
            {t("about.thirdParty")}
          </DialogDescription>
        </DialogHeader>
        <LegalNotices />
      </>
    );
  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("about.title")}</DialogTitle>
        <DialogDescription>{t("about.description")}</DialogDescription>
      </DialogHeader>

      <div className="grid gap-4">
        <div className="flex items-center gap-4">
          <Logo size={48} className="shrink-0" />
          <div className="min-w-0">
            <div className="font-display text-xl font-semibold tracking-tight">
              {displayName}
            </div>
            <div className="font-mono text-xs text-muted-foreground">
              {version
                ? t("about.version", { version })
                : version === undefined
                  ? t("common.loading")
                  : t("about.versionUnavailable")}
            </div>
          </div>
        </div>

        <p className="text-sm leading-relaxed text-muted-foreground">
          {t("about.tagline")}
        </p>

        <UpdatePanel />

        <div className="grid gap-2">
          <Button
            variant="secondary"
            size="sm"
            className="justify-start"
            onClick={() => {
              setSourceError(false);
              void openUrl(REPO_URL).catch(() => setSourceError(true));
            }}
          >
            <Code2 className="h-4 w-4" /> {t("about.sourceRepo")}
            <ExternalLink className="ml-auto h-3.5 w-3.5 opacity-60" />
          </Button>
          {sourceError && (
            <p role="alert" className="break-all text-sm text-destructive">
              {t("common.loadFailed")}{" "}
              <span className="select-text">{REPO_URL}</span>
            </p>
          )}
          <button
            type="button"
            ref={link}
            onClick={() => setNotices(true)}
            className="justify-self-start rounded-sm px-1 py-2 text-xs text-muted-foreground underline-offset-4 hover:underline focus-visible:outline-2 focus-visible:outline-ring"
          >
            {t("about.license")}
          </button>
        </div>
      </div>
    </>
  );
}
