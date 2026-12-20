import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useState } from "react";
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
}: {
  controller: SettingsController;
}) {
  const { t } = useTranslation();
  const s = c.settings;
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
              {s.download_dir && (
                <p
                  className="mt-1 break-all font-mono text-[11px]"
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
              disabled={c.saving}
              onClick={() => void c.chooseDownloadDir()}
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

export function PersonalDownloadLimit({
  owner,
  device,
}: {
  owner: string;
  device: string;
}) {
  const { t } = useTranslation();
  const [limit, set] = useState<number | null>();
  const [custom, customize] = useState(false);
  const [draft, edit] = useState("");
  const [busy, work] = useState(false);
  const [failed, fail] = useState(false);
  const [attempt, retry] = useState(0);
  useEffect(() => {
    let active = true;
    void deviceSettings(owner, device)
      .downloadLimit()
      .then((value) => {
        if (!active) return;
        set(value);
        customize(value !== null && ![0, 10, 50, 100].includes(value));
        edit(String(value ?? 50));
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      active = false;
    };
  }, [owner, device, attempt]);
  async function save(next: number | null) {
    work(true);
    fail(false);
    try {
      set(await deviceSettings(owner, device).setDownloadLimit(next));
      customize(next !== null && ![0, 10, 50, 100].includes(next));
    } catch {
      fail(true);
    } finally {
      work(false);
    }
  }
  const n = Number(draft);
  return (
    <>
      <SettingsRow
        id="setting-personal-download-limit"
        title={t("deviceSettings.limit")}
        desc={t("deviceSettings.limitHint")}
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
                edit(String(limit || 50));
                customize(true);
              } else void save(v === "all" ? null : Number(v));
            }}
          >
            {limit === undefined && (
              <option value="loading">{t("common.loading")}</option>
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
        <div className="flex items-center justify-end gap-2">
          <input
            type="number"
            aria-label={t("deviceSettings.custom")}
            className={SELECT_CLASS}
            disabled={busy}
            min={1}
            max={1048576}
            value={draft}
            onChange={(e) => edit(e.target.value)}
          />{" "}
          MiB
          <Button
            type="button"
            size="sm"
            disabled={
              busy ||
              !Number.isInteger(n) ||
              n < 1 ||
              n > 1048576 ||
              n === limit
            }
            onClick={() => void save(n)}
          >
            {t("common.save")}
          </Button>
        </div>
      )}
      {failed && (
        <p role="alert" className="text-xs text-destructive">
          {t("deviceSettings.error")}{" "}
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
