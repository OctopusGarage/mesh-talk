import { AppSelect } from "@/components/ui/app-select";
import {
  useEffectEvent,
  useEffect,
  useState,
  useId,
  useRef,
  useLayoutEffect,
} from "react";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { deviceSettings } from "@/lib/api/deviceSettings";
import { FolderOpen } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { AttachmentReceiveSettings } from "../AttachmentReceiveSettings";
import { SELECT_CLASS, SettingsRow } from "./primitives";
import type { SettingsController } from "./useSettingsController";
export function FileSettings({
  controller: c,
  limitDraft,
  onLimitDraft,
  onLimitSaving,
}: {
  controller: SettingsController;
  limitDraft?: string;
  onLimitSaving?: (saving: boolean) => void;
  onLimitDraft?: (value: string | undefined) => void;
}) {
  const { t } = useTranslation();
  const s = c.settings;
  const folderButton = useRef<HTMLButtonElement>(null);
  const restoreFolder = useRef(false);
  useLayoutEffect(() => {
    if (!restoreFolder.current || c.saving || c.choosingFolder) return;
    restoreFolder.current = false;
    if (document.activeElement === document.body)
      folderButton.current?.focus({ preventScroll: true });
  }, [c.saving, c.choosingFolder]);
  const owner = useAuth((state) => state.user?.id);
  const device = useChat((state) => state.myId);
  return (
    <>
      <AttachmentReceiveSettings />
      <p className="pb-4 text-xs leading-relaxed text-muted-foreground">
        {t("settings.attachmentOverrides")}
      </p>
      {owner && device && (
        <PersonalDownloadLimit
          key={owner + ":" + device}
          initialDraft={limitDraft}
          onDraft={onLimitDraft}
          onSaving={onLimitSaving}
          owner={owner}
          device={device}
        />
      )}
      {s && (
        <SettingsRow
          id="setting-download-folder"
          icon={<FolderOpen className="h-4 w-4" />}
          title={t("settings.downloadFolder")}
          desc={
            <>
              {t(
                s.download_dir
                  ? "settings.downloadFolderSet"
                  : "settings.downloadFolderDesc",
              )}
              {c.saving && c.savingCategory === "files" && (
                <span role="status">{t("settings.savingFolder")}</span>
              )}
              {c.savedCategory === "files" &&
                !c.saving &&
                !c.loadError &&
                !c.errors?.files && (
                  <span role="status"> · {t("settings.saved")}</span>
                )}
              {s.download_dir && (
                <p
                  className="mt-1 whitespace-pre-wrap break-all font-mono text-[11px]"
                  title={s.download_dir}
                >
                  {s.download_dir}
                </p>
              )}
            </>
          }
          control={
            <Button
              id="setting-download-folder"
              variant="secondary"
              size="sm"
              aria-label={t(
                s.download_dir
                  ? "settings.changeDownloadFolder"
                  : "settings.chooseFolder",
              )}
              disabled={c.saving || c.choosingFolder}
              aria-busy={c.choosingFolder}
              ref={folderButton}
              onClick={() => {
                restoreFolder.current = true;
                void c.chooseDownloadDir();
              }}
            >
              {t(
                s.download_dir
                  ? "settings.changeFolder"
                  : "settings.chooseFolder",
              )}
            </Button>
          }
        />
      )}
    </>
  );
}

// Retiring the settings page does not cancel an accepted native write.
const limitWrites = new Map<string, Promise<number | null>>();

export function PersonalDownloadLimit({
  owner,
  device,
  initialDraft,
  onDraft,
  onSaving,
}: {
  initialDraft?: string;
  onSaving?: (saving: boolean) => void;
  onDraft?: (value: string | undefined) => void;
  owner: string;
  device: string;
}) {
  const { t } = useTranslation();
  const key = JSON.stringify([owner, device]);
  const restore = useRef(initialDraft);
  const clearSavedDraft = useEffectEvent(() => onDraft?.(undefined));
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const [limit, set] = useState<number | null>();
  const [custom, customize] = useState(false);
  const [draft, edit] = useState("");
  const [busy, work] = useState(false);
  const [failed, fail] = useState(false);
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let active = true;
    const read = () => deviceSettings(owner, device).downloadLimit();
    const pending = limitWrites.get(key);
    void (pending ? pending.then(read, read) : read())
      .then((value) => {
        if (!active) return;
        if (
          restore.current !== undefined &&
          String(value) === restore.current
        ) {
          restore.current = undefined;
          clearSavedDraft();
        }
        set(value);
        customize(
          restore.current !== undefined ||
            (value !== null && ![0, 10, 50, 100].includes(value)),
        );
        edit(restore.current ?? String(value || 50));
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      active = false;
    };
  }, [owner, device, attempt, key]);
  const returnToLimit = useRef(false);
  useLayoutEffect(() => {
    if (busy || !returnToLimit.current) return;
    returnToLimit.current = false;
    if (document.activeElement === document.body)
      document.getElementById("setting-personal-download-limit")?.focus();
  }, [busy, custom]);
  async function save(next: number | null, fromEditor = false) {
    work(true);
    onSaving?.(true);
    fail(false);
    try {
      const write = deviceSettings(owner, device).setDownloadLimit(next);
      limitWrites.set(key, write);
      const saved = await write.finally(() => {
        if (limitWrites.get(key) === write) limitWrites.delete(key);
      });
      if (!mounted.current) return;
      if (fromEditor || String(saved) === draft) onDraft?.(undefined);
      set(saved);
      const preset = saved === null || [0, 10, 50, 100].includes(saved);
      returnToLimit.current = custom && preset;
      customize(!preset);
    } catch {
      fail(true);
    } finally {
      work(false);
      onSaving?.(false);
    }
  }
  const n = Number(draft);
  const invalid = !Number.isInteger(n) || n < 1 || n > 1048576;
  const hint = useId();
  return (
    <>
      <SettingsRow
        id="setting-personal-download-limit"
        title={t("deviceSettings.limit")}
        desc={
          <>
            {t("deviceSettings.limitHint")}
            {busy && (
              <span role="status">{t("deviceSettings.savingLimit")}</span>
            )}
            {custom && limit !== undefined && (
              <span role="status" className="block">
                {t("deviceSettings.savedLimit", {
                  limit:
                    limit === null
                      ? t("deviceSettings.all")
                      : limit === 0
                        ? t("deviceSettings.never")
                        : limit + " MiB",
                })}
              </span>
            )}
          </>
        }
        control={
          <AppSelect
            id="setting-personal-download-limit"
            className={SELECT_CLASS}
            disabled={busy || limit === undefined}
            value={
              limit === undefined
                ? "loading"
                : custom
                  ? "custom"
                  : (limit ?? "all")
            }
            onChange={(e) => {
              const v = e.target.value;
              if (v === "custom") {
                customize(true);
              } else void save(v === "all" ? null : Number(v));
            }}
          >
            {limit === undefined && (
              <option value="loading">
                {t(failed ? "common.loadFailed" : "common.loading")}
              </option>
            )}
            <option value="0">{t("deviceSettings.never")}</option>
            {[10, 50, 100].map((n) => (
              <option key={n} value={n}>
                {n} MiB
              </option>
            ))}
            <option value="all">{t("deviceSettings.all")}</option>
            <option value="custom">{t("deviceSettings.custom")}</option>
          </AppSelect>
        }
      />
      {custom && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <input
            aria-invalid={invalid}
            aria-describedby={invalid ? hint : undefined}
            type="number"
            aria-label={t("deviceSettings.custom")}
            className={SELECT_CLASS}
            disabled={busy}
            min={1}
            max={1048576}
            value={draft}
            onChange={(e) => {
              edit(e.target.value);
              onDraft?.(
                e.target.value === String(limit) ? undefined : e.target.value,
              );
            }}
          />{" "}
          MiB
          <Button
            type="button"
            size="sm"
            disabled={busy || invalid || n === limit}
            onClick={() => void save(n, true)}
          >
            {t("common.save")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => {
              onDraft?.(undefined);
              edit(String(limit || 50));
              customize(limit != null && ![0, 10, 50, 100].includes(limit));
              fail(false);
              document
                .getElementById("setting-personal-download-limit")
                ?.focus();
            }}
          >
            {t("common.cancel")}
          </Button>
          {invalid && (
            <span
              id={hint}
              className="w-full text-end text-xs text-destructive"
              role="status"
            >
              {t("deviceSettings.limitRange")}
            </span>
          )}
        </div>
      )}
      {failed && (
        <p role="alert" className="text-xs text-destructive">
          {t(
            limit === undefined ? "common.loadFailed" : "deviceSettings.error",
          )}{" "}
          {limit !== undefined && (
            <span>
              {t("deviceSettings.currentLimit", {
                value:
                  limit === null
                    ? t("deviceSettings.all")
                    : limit === 0
                      ? t("deviceSettings.never")
                      : `${limit} MiB`,
              })}
            </span>
          )}
          {limit === undefined && (
            <button
              type="button"
              onClick={() => {
                fail(false);
                retry((n) => n + 1);
              }}
            >
              {t("common.retry")}
            </button>
          )}
        </p>
      )}
    </>
  );
}
