import { AppSelect } from "@/components/ui/app-select";
import { AccountTotpSettings } from "./AccountTotpSettings";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { EyeOff, KeyRound, Plug, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import type { AppSettings } from "@/lib/types";
import {
  localAgentAccess,
  type LocalAgentAccess,
} from "@/lib/api/localAgentAccess";
import { isMacOverlay } from "@/lib/platform";
import { errorMessage } from "@/lib/error";
import { HiddenContactsDialog } from "../HiddenContactsDialog";
import { SettingsRow, SettingsSection, SELECT_CLASS } from "./primitives";
import type { SettingsController } from "./useSettingsController";

export function SecuritySettings({
  controller: c,
  onVisibility,
  onNotifications,
  presetDraft: pendingPreset,
  onDraftChange: setPreset,
  onAgentSettings,
}: {
  controller: SettingsController;
  onVisibility: () => void;
  onNotifications: () => void;
  presetDraft: AppSettings["privacy_level"] | null;
  onDraftChange: (draft: AppSettings["privacy_level"] | null) => void;
  onAgentSettings: () => void;
}) {
  const { t } = useTranslation();
  const s = c.settings;
  const preset = pendingPreset ?? s?.privacy_level ?? "balanced";
  const draft = !!s && preset !== "custom" && preset !== s.privacy_level;
  useEffect(() => {
    if (pendingPreset && pendingPreset === s?.privacy_level) setPreset(null);
  }, [s?.privacy_level, pendingPreset, setPreset]);
  if (!s) return null;
  const customize = (patch: Partial<AppSettings>) => {
    void c.update({ ...patch, privacy_level: "custom" }, "privacy");
  };
  const icon = <ShieldCheck className="h-4 w-4" />;
  return (
    <>
      <SettingsSection>
        <SettingsRow
          id="setting-privacy-level"
          icon={icon}
          title={t("settings.privacyLevel")}
          desc={t(
            draft ? "settings.presetEffects" : "settings.privacyLevelDesc",
          )}
          control={
            <AppSelect
              id="setting-privacy-level"
              value={preset}
              disabled={c.saving}
              onChange={(e) =>
                setPreset(e.target.value as AppSettings["privacy_level"])
              }
              className={SELECT_CLASS}
            >
              {s.privacy_level === "custom" && (
                <option value="custom" disabled>
                  {t("settings.devicePresetCustom")}
                </option>
              )}
              {(["balanced", "private", "strict"] as const).map((level) => (
                <option key={level} value={level}>
                  {t(`settings.level_${level}`)}
                </option>
              ))}
            </AppSelect>
          }
        />
        {draft && (
          <div className="flex flex-wrap items-center justify-end gap-3 pb-3 pt-2">
            <p className="min-w-[min(100%,14rem)] flex-1 text-xs leading-relaxed text-muted-foreground">
              {t("settings.privacyEffectiveState")}{" "}
              {t("settings.resolvePreset")}
            </p>
            <Button
              size="sm"
              variant="outline"
              disabled={c.saving}
              onClick={() => setPreset(null)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              size="sm"
              disabled={c.saving}
              onClick={() =>
                void c.update({ privacy_level: preset }, "privacy")
              }
            >
              {t("settings.applyPreset")}
            </Button>
          </div>
        )}
      </SettingsSection>
      <SettingsSection title={t("settings.sections.lockAndLogin")}>
        <SettingsRow
          id="setting-auto-lock"
          icon={<KeyRound className="h-4 w-4" />}
          title={t("settings.autoLock")}
          desc={t("settings.autoLockDesc")}
          control={
            <AppSelect
              id="setting-auto-lock"
              value={s.auto_lock_seconds}
              disabled={c.saving || draft}
              className={SELECT_CLASS}
              onChange={(e) =>
                customize({ auto_lock_seconds: Number(e.target.value) })
              }
            >
              <option value={0}>{t("settings.lockOff")}</option>
              <option value={60}>{t("settings.lockOneMinute")}</option>
              <option value={600}>{t("settings.lockTenMinutes")}</option>
            </AppSelect>
          }
        />
        <SettingsRow
          id="setting-lock-when-hidden"
          icon={<KeyRound className="h-4 w-4" />}
          title={t("settings.lockWhenHidden")}
          desc={t("settings.lockWhenHiddenDesc")}
          control={
            <Switch
              id="setting-lock-when-hidden"
              checked={s.lock_when_hidden}
              disabled={c.saving || draft}
              onCheckedChange={(on) => customize({ lock_when_hidden: on })}
            />
          }
        />
        <SettingsRow
          id="setting-stay-signed-in"
          icon={<KeyRound className="h-4 w-4" />}
          title={t("settings.staySignedIn")}
          desc={
            <>
              {t("settings.staySignedInDesc")}
              <p className="mt-1">
                {t(
                  s.stay_signed_in
                    ? "settings.savedLoginEnabled"
                    : "settings.savedLoginDisabled",
                )}
              </p>
              <p className="mt-1">{t("settings.scopeComputer")}</p>
            </>
          }
          control={
            <Switch
              id="setting-stay-signed-in"
              checked={s.stay_signed_in}
              disabled={c.saving}
              onCheckedChange={(on) =>
                void c.update({ stay_signed_in: on }, "privacy")
              }
            />
          }
        />
        {isMacOverlay() && (
          <SettingsRow
            id="setting-startup-verification"
            icon={<KeyRound className="h-4 w-4" />}
            title={t("settings.startupVerification")}
            desc={
              <>
                {t("settings.startupVerificationDesc")}
                <p className="mt-1">{t("settings.startupVerificationLocal")}</p>
                <p className="mt-1">{t("settings.scopeComputer")}</p>
              </>
            }
            control={
              <Switch
                id="setting-startup-verification"
                checked={s.startup_verification ?? true}
                disabled={c.saving || !s.stay_signed_in}
                onCheckedChange={(on) =>
                  void c.update({ startup_verification: on }, "privacy")
                }
              />
            }
          />
        )}
      </SettingsSection>
      <AccountTotpSettings />
      <SettingsSection title={t("settings.sections.clipboard")}>
        <SettingsRow
          id="setting-confirm-copy"
          icon={icon}
          title={t("settings.confirmCopy")}
          desc={t("settings.confirmCopyDesc")}
          control={
            <Switch
              id="setting-confirm-copy"
              checked={s.confirm_sensitive_copy}
              disabled={c.saving || draft}
              onCheckedChange={(on) =>
                customize({ confirm_sensitive_copy: on })
              }
            />
          }
        />
        <SettingsRow
          id="setting-clipboard-clear"
          icon={icon}
          title={t("settings.clipboardClear")}
          desc={t("settings.clipboardClearDesc")}
          control={
            <AppSelect
              id="setting-clipboard-clear"
              value={s.clipboard_clear_seconds}
              disabled={c.saving || draft}
              className={SELECT_CLASS}
              onChange={(e) =>
                customize({ clipboard_clear_seconds: Number(e.target.value) })
              }
            >
              <option value={0}>{t("settings.clearOff")}</option>
              <option value={30}>{t("settings.clearThirtySeconds")}</option>
              <option value={60}>{t("settings.clearOneMinute")}</option>
            </AppSelect>
          }
        />
      </SettingsSection>
      <div id="setting-hidden-contacts" tabIndex={-1} className="pt-5">
        <SettingsSection title={t("contactVisibility.section")}>
          <SettingsRow
            icon={<EyeOff className="h-4 w-4" />}
            title={t("contactVisibility.title")}
            desc={t("contactVisibility.settingsDesc")}
            control={<HiddenContactsDialog />}
          />
        </SettingsSection>
      </div>
      <SettingsSection title={t("settings.sections.relatedPermissions")}>
        <SettingsRow
          title={t("settings.notificationPreview")}
          desc={t("settings.notificationPreviewDesc")}
          control={
            <div className="flex flex-col items-start gap-1">
              <span className="text-xs font-medium">
                {t(
                  s.notification_preview
                    ? "settings.protectionOn"
                    : "settings.protectionOff",
                )}
              </span>
              <button
                type="button"
                onClick={onNotifications}
                className="max-w-48 text-left text-xs text-signal underline underline-offset-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                {t("settings.previewSettingsLink")}
              </button>
            </div>
          }
        />
        <Button
          size="sm"
          variant="outline"
          className="h-auto max-w-full whitespace-normal"
          onClick={onVisibility}
        >
          {t("privacy.manage")}
        </Button>
        <AgentPrivacyStatus controller={c} onManage={onAgentSettings} />
      </SettingsSection>
      <div className="space-y-2 pt-4 text-xs leading-relaxed text-muted-foreground">
        <p>{t("settings.managedDeviceLimit")}</p>
        <p>{t("settings.exportLimit")}</p>
      </div>
    </>
  );
}

/** Read the integration owner's actual state; retry never changes its grants. */
function AgentPrivacyStatus({
  controller: c,
  onManage,
}: {
  controller: SettingsController;
  onManage: () => void;
}) {
  const { t } = useTranslation();
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<{
    identity: string | null;
    owner: string;
    access: LocalAgentAccess | null;
    error: string | null;
  } | null>(null);
  const lifetime = useRef({ active: false });
  useLayoutEffect(() => {
    const current = { active: true };
    lifetime.current = current;
    return () => {
      current.active = false;
    };
  }, [c.identity, c.owner, attempt]);
  useEffect(() => {
    const current = lifetime.current;
    const owner = c.owner;
    const identity = c.identity;
    setResult(null);
    if (!owner) return;
    void localAgentAccess.get(owner).then(
      (access) => {
        if (current.active) setResult({ identity, owner, access, error: null });
      },
      (cause) => {
        if (current.active)
          setResult({
            identity,
            owner,
            access: null,
            error: errorMessage(cause),
          });
      },
    );
  }, [c.identity, c.owner, attempt]);
  const current =
    result?.identity === c.identity && result.owner === c.owner ? result : null;
  const access = current?.access;
  const [clock, setClock] = useState(Date.now);
  const expired =
    !!access?.enabled &&
    (access.expired ||
      (access.expires_at_ms !== null && access.expires_at_ms <= clock));
  useEffect(() => {
    if (!access?.enabled || access.expired || access.expires_at_ms === null)
      return;
    const remaining = access.expires_at_ms - Date.now();
    if (remaining <= 0) {
      setClock(Date.now());
      return;
    }
    const timer = window.setTimeout(
      () => {
        setClock(Date.now());
        setAttempt((value) => value + 1);
      },
      Math.min(remaining, 2_147_483_647),
    );
    return () => window.clearTimeout(timer);
  }, [
    access?.enabled,
    access?.expired,
    access?.expires_at_ms,
    c.identity,
    c.owner,
  ]);
  const error = current?.error ?? access?.error;
  const loading = !!c.owner && !current;
  return (
    <section data-testid="privacy-agent-status" className="border-t pt-2">
      <SettingsRow
        icon={<Plug className="h-4 w-4" />}
        title={t("agentAccess.title")}
        desc={t("agentAccess.privacyStatusDescription")}
        control={
          <Button
            size="sm"
            variant="outline"
            disabled={!c.owner}
            onClick={onManage}
            data-testid="manage-privacy-agent-access"
          >
            {t("agentAccess.manageAccess")}
          </Button>
        }
      />
      <div className="space-y-2 pb-3 text-xs text-muted-foreground">
        <p role="status">
          {loading
            ? t("common.loading")
            : access
              ? t(
                  expired
                    ? "agentAccess.expired"
                    : access.running
                      ? "agentAccess.running"
                      : access.enabled
                        ? "agentAccess.unavailable"
                        : "agentAccess.off",
                )
              : t("agentAccess.statusFailed")}
        </p>
        {access && (
          <p>
            {t("agentAccess.grantedConversations", {
              count: access.destinations.length,
            })}
          </p>
        )}
        {error && (
          <p role="alert" className="break-words text-destructive">
            {error}
          </p>
        )}
        {(error || (access?.enabled && !access.running && !expired)) && (
          <Button
            size="sm"
            variant="outline"
            disabled={loading}
            data-testid="retry-privacy-agent-status"
            onClick={() => setAttempt((value) => value + 1)}
          >
            {t("contactVisibility.retry")}
          </Button>
        )}
      </div>
    </section>
  );
}
