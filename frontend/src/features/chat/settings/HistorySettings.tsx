import { AppSelect } from "@/components/ui/app-select";
import { useRef, useState } from "react";
import { History } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import {
  DataRecoverySettings,
  BackupStatusSummary,
} from "../DataRecoverySettings";
import { SettingsRow, SettingsError, SELECT_CLASS } from "./primitives";
import { HistoryStorageSummary } from "./HistoryStorageSummary";
import { retentionTightens } from "./model";
import type { SettingsController } from "./useSettingsController";
const DAY = 86_400;
const MAX_SECONDS = 4_294_967_295;
const PRESETS = [1, 7, 30, 90];
const UNITS = [
  [1, "settings.unitSeconds"],
  [60, "settings.unitMinutes"],
  [3600, "settings.unitHours"],
  [DAY, "settings.unitDays"],
] as const;

export function HistorySettings({
  controller: c,
}: {
  controller: SettingsController;
}) {
  const { t } = useTranslation();
  const s = c.settings;
  const [pending, setPending] = useState<number | null>(null);
  const [custom, setCustom] = useState(false);
  const [amount, setAmount] = useState("");
  const [unit, setUnit] = useState(1);
  const seconds = Number(amount) * unit;
  const current = s?.retention_seconds || (s?.retention_days ?? 0) * DAY;
  const save = async (duration: number) => {
    const wholeDays = duration % DAY === 0;
    const saved = await c.update(
      {
        retention_days: wholeDays ? duration / DAY : 0,
        retention_seconds: wholeDays ? 0 : duration,
      },
      "history",
    );
    if (saved) {
      setPending(null);
      setCustom(false);
    }
  };
  const choose = (duration: number) => {
    if (retentionTightens(current, duration)) setPending(duration);
    else void save(duration);
  };
  const [backupOpen, setBackupOpen] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [cloud, setCloud] = useState<{
    account_id: string;
    created_at_ms: number;
  }>();
  const cancelRef = useRef<HTMLButtonElement>(null);
  return (
    <>
      {s && <HistoryStorageSummary identity={c.identity} />}
      {s && (
        <SettingsRow
          id="setting-retention"
          icon={<History className="h-4 w-4" />}
          title={t("settings.retention")}
          desc={
            <>
              <p>{t("settings.retentionDesc")}</p>
              {custom && (
                <div className="mt-2 flex flex-wrap gap-2">
                  <input
                    type="number"
                    min={1}
                    max={Math.floor(MAX_SECONDS / unit)}
                    step={1}
                    className={SELECT_CLASS + " w-28"}
                    aria-label={t("settings.retention")}
                    value={amount}
                    onChange={(e) => setAmount(e.target.value)}
                    disabled={c.saving}
                  />
                  <AppSelect
                    className={SELECT_CLASS}
                    aria-label={t("settings.durationUnit")}
                    value={unit}
                    onChange={(e) => setUnit(Number(e.target.value))}
                    disabled={c.saving}
                  >
                    {UNITS.map(([factor, label]) => (
                      <option key={factor} value={factor}>
                        {t(label)}
                      </option>
                    ))}
                  </AppSelect>
                  <Button
                    size="sm"
                    disabled={
                      c.saving ||
                      !Number.isInteger(Number(amount)) ||
                      seconds < 1 ||
                      seconds > MAX_SECONDS ||
                      current === seconds
                    }
                    onClick={() => choose(seconds)}
                  >
                    {t("common.save")}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setCustom(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                </div>
              )}
            </>
          }
          control={
            <AppSelect
              id="setting-retention"
              data-testid="settings-retention-select"
              value={
                custom
                  ? "custom"
                  : s.retention_seconds
                    ? "saved"
                    : s.retention_days
              }
              disabled={c.saving}
              className={SELECT_CLASS}
              onChange={(e) => {
                const value = e.target.value;
                setCustom(value === "custom");
                if (value === "custom") {
                  setAmount(String(current || 30));
                  setUnit(1);
                } else if (value !== "saved") choose(Number(value) * DAY);
              }}
            >
              <option value={0}>{t("settings.retentionForever")}</option>
              {PRESETS.map((days) => (
                <option key={days} value={days}>
                  {days === 1
                    ? t("composer.oneDay")
                    : t("settings.retentionDays", { count: days })}
                </option>
              ))}
              {!!s.retention_seconds && (
                <option value="saved">{s.retention_seconds} s</option>
              )}
              {!!s.retention_days && !PRESETS.includes(s.retention_days) && (
                <option value={s.retention_days}>
                  {t("settings.retentionDays", { count: s.retention_days })}
                </option>
              )}
              <option value="custom">{t("settings.level_custom")}…</option>
            </AppSelect>
          }
        />
      )}
      <div id="setting-backup" tabIndex={-1} className="pt-5">
        <SettingsRow
          title={t("recovery.createBackup")}
          desc={t("recovery.exportIntro")}
          control={
            <DataRecoverySettings
              cloud={cloud}
              open={backupOpen}
              onOpenChange={setBackupOpen}
              onBackupCreated={(receipt) => {
                setCloud(receipt);
                setRefresh((value) => value + 1);
              }}
            />
          }
        />
        <BackupStatusSummary cloud={cloud} refreshToken={refresh} />
      </div>
      <Dialog
        open={pending !== null && !backupOpen}
        onOpenChange={(open) => {
          if (!open && !c.saving) setPending(null);
        }}
      >
        <DialogContent
          className="max-h-[calc(100vh-2rem)] supports-[height:100dvh]:max-h-[calc(100dvh-2rem)] max-w-md overflow-y-auto"
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            cancelRef.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("settings.retentionConfirmTitle")}</DialogTitle>
            <DialogDescription>
              {pending && pending % DAY === 0
                ? t("settings.retentionConfirmDesc", { count: pending / DAY })
                : t("settings.confirmSeconds", { count: pending })}
            </DialogDescription>
          </DialogHeader>
          <SettingsError
            error={c.errors.history ?? null}
            onRetry={c.reload}
            onDismiss={() => c.clearError("history")}
          />
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              ref={cancelRef}
              variant="secondary"
              disabled={c.saving}
              onClick={() => setPending(null)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="outline"
              disabled={c.saving}
              onClick={() => {
                setBackupOpen(true);
              }}
            >
              {t("settings.retentionBackupFirst")}
            </Button>
            <Button
              variant="destructive"
              disabled={c.saving || pending === null || !s}
              onClick={async () => {
                if (pending !== null) await save(pending);
              }}
            >
              {c.saving ? t("settings.saving") : t("settings.retentionConfirm")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
