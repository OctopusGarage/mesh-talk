import {
  Check,
  ChevronRight,
  Copy,
  Monitor,
  PanelsTopLeft,
  Smartphone,
  Tablet,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { DeviceInfo } from "@/lib/api/chat";
import { presenceLabel } from "@/store/presence";
import { useCopyFeedback } from "./useCopyFeedback";
import { Button } from "@/components/ui/button";

import { systemName } from "./personalDevice";

export interface PersonalDevice {
  id: string;
  title: string;
  own: boolean;
  phone: boolean;
  info?: DeviceInfo;
  online: boolean;
  age: number | null;
  unknown: boolean;
  duplicate: boolean;
}

/** Shared device identity. Presence and sync come from different owners. */
export function DeviceIdentity({
  device,
  details = false,
}: {
  device: Pick<PersonalDevice, "id" | "title" | "phone" | "info"> &
    Partial<Pick<PersonalDevice, "own" | "duplicate">>;
  details?: boolean;
}) {
  const { t } = useTranslation();
  const { id, own, phone, info, title, duplicate } = device;
  const Icon =
    info?.platform === "ipad"
      ? Tablet
      : info?.platform === "iphone" || info?.platform === "android"
        ? Smartphone
        : phone
          ? PanelsTopLeft
          : Monitor;
  const channel =
    info?.channel === "dev"
      ? t("personal.development")
      : info?.channel === "nightly"
        ? "Nightly"
        : "";
  const system = systemName(info, true);
  const client = phone ? "PWA" : info ? t("personal.desktop") : "";
  const subtitle = [system, client].filter((v) => v && v !== title).join(" · ");
  return (
    <>
      <span
        className={
          "flex size-9 shrink-0 items-center justify-center rounded-lg " +
          (own ? "bg-signal/10 text-signal" : "bg-muted text-muted-foreground")
        }
      >
        <Icon className="size-5" aria-hidden="true" />
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5">
          <bdi
            className={
              details ? "break-all font-medium" : "truncate font-medium"
            }
          >
            {title}
          </bdi>
          {duplicate && !details && (
            <span className="shrink-0 font-mono text-xs text-muted-foreground">
              {id.slice(-6)}
            </span>
          )}
          {own && title !== t("personal.thisDevice") && (
            <span className="rounded bg-signal/10 px-1.5 py-0.5 text-[11px] font-medium text-signal">
              {t("personal.thisDevice")}
            </span>
          )}
        </span>
        {!details && (subtitle || channel) && (
          <span className="flex flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
            {subtitle}
            {channel && (
              <span className="rounded bg-amber-500/15 px-1.5 text-[11px] font-medium text-amber-800 dark:text-amber-300">
                {channel}
              </span>
            )}
          </span>
        )}
      </span>
    </>
  );
}

export function PersonalDeviceRow({
  device,
  details = false,
}: {
  device: PersonalDevice;
  details?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const { age, online, unknown } = device;
  const duration =
    age === null || age < 60 || online || details || unknown
      ? ""
      : new Intl.RelativeTimeFormat(i18n.resolvedLanguage || "en", {
          style: "narrow",
        }).format(
          -Math.floor(age / (age >= 86400 ? 86400 : age >= 3600 ? 3600 : 60)),
          age >= 86400 ? "day" : age >= 3600 ? "hour" : "minute",
        );
  return (
    <>
      <DeviceIdentity device={device} details={details} />
      <span
        className={
          "max-w-[30%] text-right text-xs " +
          (online ? "text-verified" : "text-muted-foreground")
        }
      >
        {online && (
          <span
            aria-hidden="true"
            className="mr-1 inline-block size-1.5 rounded-full bg-current align-middle"
          />
        )}
        {online
          ? t("presence.online")
          : unknown
            ? t("personal.unknownStatus")
            : t("presence.offline")}
        {duration && <span className="block tabular-nums">{duration}</span>}
      </span>
      {!details && (
        <ChevronRight
          aria-hidden="true"
          className="size-4 shrink-0 text-muted-foreground"
        />
      )}
    </>
  );
}

export function DeviceDetails({ device }: { device: PersonalDevice }) {
  const { t } = useTranslation();
  const { status, copy } = useCopyFeedback();
  const { id, info, phone, online, age, unknown } = device;
  const system = systemName(info);
  const channel =
    info?.channel === "dev"
      ? t("personal.development")
      : info?.channel === "nightly"
        ? "Nightly"
        : info?.channel === "stable"
          ? t("personal.stable")
          : "";
  const client = [
    phone ? "PWA" : info ? t("personal.desktop") : "",
    info?.version,
    channel,
  ]
    .filter(Boolean)
    .join(" · ");
  return (
    <>
      <div className="flex items-center gap-3 py-3 text-sm">
        <PersonalDeviceRow device={device} details />
      </div>
      {!online && !unknown && age !== null && (
        <p className="mb-2 text-xs text-muted-foreground">
          {presenceLabel({ online: false, last_seen_secs: age }, t)}
        </p>
      )}
      <dl className="space-y-3 border-y py-3 text-[13px]">
        {system && (
          <div className="flex justify-between gap-4">
            <dt className="text-muted-foreground">{t("personal.system")}</dt>
            <dd className="min-w-0 break-words text-right">{system}</dd>
          </div>
        )}
        {client && (
          <div className="flex justify-between gap-4">
            <dt className="text-muted-foreground">{t("personal.client")}</dt>
            <dd className="min-w-0 break-words text-right">{client}</dd>
          </div>
        )}
        <div>
          <dt className="text-muted-foreground">
            {t("memberProfile.deviceId")}
          </dt>
          <dd className="flex items-center justify-between gap-2">
            <code className="select-all break-all font-mono text-xs">{id}</code>
            <Button
              size="icon"
              variant="ghost"
              className="size-8 shrink-0"
              aria-label={
                t("common.copy") + " · " + t("memberProfile.deviceId")
              }
              onClick={() => void copy(() => navigator.clipboard.writeText(id))}
            >
              {status === "copied" ? (
                <Check className="size-4 text-verified" />
              ) : (
                <Copy className="size-4" />
              )}
            </Button>
          </dd>
        </div>
      </dl>
      <div role="status" className="text-xs">
        {status === "failed"
          ? t("common.copyFailed")
          : status === "copied"
            ? t("common.copied")
            : null}
      </div>
      {(!info || !online) && (
        <p className="mt-2 text-xs text-muted-foreground">
          {t(info ? "personal.lastReport" : "personal.unavailable")}
        </p>
      )}
    </>
  );
}
