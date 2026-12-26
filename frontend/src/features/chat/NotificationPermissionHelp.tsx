import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useEffect, useRef, useState } from "react";
import { SettingsRow } from "./settings/primitives";
import { Bell, Check, ExternalLink } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { notifications } from "@/lib/api/notifications";
import { useNotificationPermission } from "@/lib/notify";

export function NotificationPermissionHelp({
  standalone = false,
}: { standalone?: boolean } = {}) {
  const { t } = useTranslation();
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const permission = useNotificationPermission((s) => s.permission);
  const checking = useNotificationPermission((s) => s.checking);
  const requesting = useNotificationPermission((s) => s.requesting);
  const refresh = useNotificationPermission((s) => s.refresh);
  const enable = useNotificationPermission((s) => s.enable);
  const [attempted, setAttempted] = useState(false);
  const [opening, setOpening] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);
  const [opened, setOpened] = useState(false);
  useEffect(() => {
    setOpenFailed(false);
    setOpened(false);
    setAttempted(false);
  }, [permission?.status]);
  const busy = checking || requesting || opening;
  const status = permission?.status;
  const allowed = status === "granted";
  const title = t(`notificationPermission.${status ?? "checking"}`);
  const instructions = t(
    status === "prompt" && !attempted && permission?.platform === "macos"
      ? "notificationPermission.macFirstRequest"
      : `notificationPermission.instructions.${permission?.platform ?? "other"}`,
  );
  const pending = useRef(false);
  const canOpen = permission?.can_open_settings;
  const prompt = status === "prompt" && !attempted;
  const id = standalone ? "permission-notifications" : undefined;
  async function open() {
    if (pending.current || busy) return;
    pending.current = true;
    setOpening(true);
    setOpenFailed(false);
    setOpened(false);
    try {
      await notifications.openSettings();
      if (active.current) setOpened(true);
    } catch {
      if (active.current) setOpenFailed(true);
    } finally {
      pending.current = false;
      if (active.current) setOpening(false);
    }
  }
  const recheck = (
    <Button
      id={!canOpen && !prompt ? id : undefined}
      type="button"
      size="sm"
      variant="ghost"
      disabled={busy}
      onClick={() => void refresh()}
    >
      {t(
        checking
          ? "notificationPermission.checking"
          : "notificationPermission.checkAgain",
      )}
    </Button>
  );
  const settings = canOpen && (
    <Button
      type="button"
      size="sm"
      id={!prompt ? id : undefined}
      variant={allowed ? "ghost" : "outline"}
      disabled={busy}
      onClick={open}
    >
      {t(
        allowed ? "permissions.manage" : "notificationPermission.openSettings",
      )}
      {!standalone && <ExternalLink aria-hidden />}
    </Button>
  );
  const action =
    prompt || requesting ? (
      <Button
        type="button"
        size="sm"
        id={id}
        variant={standalone ? "outline" : "default"}
        disabled={busy}
        onClick={() => {
          setAttempted(true);
          void enable(() => active.current);
        }}
      >
        {t(
          requesting
            ? "notificationPermission.requesting"
            : standalone
              ? "permissions.enable"
              : "notificationPermission.allow",
        )}
      </Button>
    ) : (
      settings || recheck
    );
  const message = (
    <span
      role="status"
      className={
        allowed
          ? "inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-400"
          : ""
      }
    >
      {allowed && <Check aria-hidden className="size-3.5" />}
      {title}
    </span>
  );
  const recovery = openFailed && (
    <p role="alert" className="text-destructive">
      {t("notificationPermission.openFailed")}{" "}
      {t("notificationPermission.instructions." + permission?.platform)}
    </p>
  );
  if (standalone)
    return (
      <div data-testid="notification-permission">
        <SettingsRow
          id={id}
          icon={<Bell className="size-4" />}
          title={t("settings.notifications")}
          desc={
            <>
              {message}
              {!canOpen && status && !allowed && <p>{instructions}</p>}
              {recovery}
            </>
          }
          control={action}
        />
      </div>
    );
  return (
    <div
      data-testid="notification-permission"
      className="min-w-0 space-y-2 text-xs leading-5"
    >
      <div className="flex flex-wrap items-center gap-2">
        {message}
        {!allowed && status && action}
      </div>
      {allowed ? (
        <p>{t("notificationPermission.allowedHint")}</p>
      ) : (
        status && (
          <>
            {recovery}
            {!openFailed &&
              (!canOpen || (attempted && status === "prompt")) && (
                <p>{instructions}</p>
              )}
            {canOpen && (
              <details>
                <DisclosureSummary className="w-fit cursor-pointer text-muted-foreground hover:text-foreground">
                  {t("permissions.more")}
                </DisclosureSummary>
                <div className="mt-1 space-y-1 text-muted-foreground">
                  {!openFailed && !(attempted && status === "prompt") && (
                    <p>{instructions}</p>
                  )}
                  {opened && <p>{t("notificationPermission.returnHint")}</p>}
                  <div className="flex flex-wrap gap-1">
                    {prompt && settings}
                    {recheck}
                  </div>
                </div>
              </details>
            )}
          </>
        )
      )}
    </div>
  );
}
