import { AppSelect } from "@/components/ui/app-select";
import { useState } from "react";
import { Hourglass } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import type { TemporaryChatInfo } from "@/lib/types";

import {
  day,
  minute,
  limit,
  toTemporaryChat,
  type Lifetime,
} from "./temporaryLifetime";
function lengthLabel(minutes: number, lang: string) {
  const divisor = minutes % day === 0 ? day : minutes % 60 === 0 ? 60 : 1;
  return new Intl.NumberFormat(lang, {
    style: "unit",
    unit: divisor === day ? "day" : divisor === 60 ? "hour" : "minute",
    unitDisplay: "long",
  }).format(minutes / divisor);
}
const field = "h-9 w-full min-w-0 rounded-md border bg-background px-2 text-sm";
function Duration({
  value,
  onChange,
}: {
  value: number;
  onChange: (minutes: number) => void;
}) {
  const { t, i18n } = useTranslation();
  const presets = [60, 720, day, 3 * day, 7 * day, 30 * day];
  const [custom, setCustom] = useState(() => !presets.includes(value));
  const [unit, setUnit] = useState(1);
  return (
    <div className="flex items-center gap-2">
      <AppSelect
        aria-label={t("temporary.duration")}
        className={field}
        value={custom ? "custom" : value}
        onChange={(e) => {
          const editing = e.target.value === "custom";
          setCustom(editing);
          setUnit(1);
          if (!editing) onChange(Number(e.target.value));
        }}
      >
        {presets.map((n) => (
          <option key={n} value={n}>
            {lengthLabel(n, i18n.language)}
          </option>
        ))}
        <option value="custom">{t("temporary.custom")}</option>
      </AppSelect>
      {custom && (
        <>
          <Input
            aria-label={t("temporary.custom")}
            type="number"
            min={1}
            max={Math.floor(limit / unit)}
            value={value > 0 ? value / unit : ""}
            onChange={(e) => onChange(Number(e.target.value) * unit)}
          />
          <AppSelect
            className={field}
            aria-label={t("temporary.unit")}
            value={unit}
            onChange={(e) => {
              const next = Number(e.target.value);
              onChange((value / unit) * next);
              setUnit(next);
            }}
          >
            {[1, 60, day].map((n) => (
              <option key={n} value={n}>
                {lengthLabel(n, i18n.language)}
              </option>
            ))}
          </AppSelect>
        </>
      )}
    </div>
  );
}
export function TemporaryOptions({
  locked = false,
  value,
  onChange,
  disabled,
}: {
  locked?: boolean;
  value: Lifetime;
  onChange: (value: Lifetime) => void;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  const update = (patch: Partial<Lifetime>) => onChange({ ...value, ...patch });
  return (
    <fieldset disabled={disabled} className="min-w-0 space-y-2 text-sm">
      {!locked && (
        <label className="flex items-center gap-2 font-medium">
          <input
            type="checkbox"
            checked={value.mode !== "normal"}
            onChange={(e) =>
              update({ mode: e.target.checked ? "idle" : "normal" })
            }
          />
          <Hourglass className="size-4" />
          {t("temporary.title")}
        </label>
      )}
      {value.mode !== "normal" && (
        <div className="space-y-2 rounded-lg border p-3">
          <AppSelect
            className={field}
            aria-label={t("temporary.title")}
            value={value.mode}
            onChange={(e) =>
              update({ mode: e.target.value as Lifetime["mode"] })
            }
          >
            {(["idle", "duration", "until"] as const).map((mode) => (
              <option value={mode} key={mode}>
                {t(`temporary.${mode}`)}
              </option>
            ))}
          </AppSelect>
          {value.mode === "until" ? (
            <Input
              type="datetime-local"
              aria-label={t("temporary.until")}
              value={value.until}
              onChange={(e) => update({ until: e.target.value })}
            />
          ) : (
            <Duration
              value={value.duration}
              onChange={(duration) => update({ duration })}
            />
          )}
          {value.mode === "idle" && (
            <>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={value.cap !== 0}
                  onChange={(e) =>
                    update({
                      cap: e.target.checked
                        ? Math.max(value.duration, 30 * day)
                        : 0,
                    })
                  }
                />
                {t("temporary.cap")}
              </label>
              {value.cap !== 0 && (
                <Duration
                  value={value.cap}
                  onChange={(cap) => update({ cap: cap || -1 })}
                />
              )}
            </>
          )}
          {toTemporaryChat(value) === null && (
            <p role="alert" className="text-xs text-destructive">
              {t("temporary.invalid")}
            </p>
          )}
          <p className="text-xs text-muted-foreground">
            {t("temporary.notice")}
          </p>
        </div>
      )}
    </fieldset>
  );
}
export function TemporaryNotice({ info }: { info: TemporaryChatInfo }) {
  const { t, i18n } = useTranslation();
  const date = (ms: number) =>
    new Intl.DateTimeFormat(i18n.language, {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(ms);
  const rule = info.idle_ms
    ? t("temporary.idleRule", {
        duration: lengthLabel(info.idle_ms / minute, i18n.language),
      })
    : null;
  return (
    <div
      role="status"
      data-testid="temporary-notice"
      className="flex shrink-0 items-start gap-2 border-b bg-muted/60 px-4 py-2 text-xs"
    >
      <Hourglass className="mt-0.5 size-4 shrink-0 text-signal" />
      <div>
        <p className="font-medium">
          {[
            t("temporary.title"),
            rule,
            t("temporary.expires", { date: date(info.expires_at_ms) }),
            info.idle_ms && info.hard_deadline_ms
              ? t("temporary.cap") + " · " + date(info.hard_deadline_ms)
              : null,
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
        <p className="text-muted-foreground">{t("temporary.notice")}</p>
      </div>
    </div>
  );
}
