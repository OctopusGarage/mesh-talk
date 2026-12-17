import { Clock, Inbox, Mailbox } from "lucide-react";
import { useTranslation } from "react-i18next";
import { MessageStatus } from "./MessageStatus";
import { useDeliveryRecovery } from "./deliveryRecovery";
import type { ChatMessage } from "@/store/conversationModel";

/** Past local runtime evidence, independent of the sender's wall clock and receipt. */
function observationAge(
  observation: ChatMessage["deliveryObservation"],
  language: string,
) {
  if (
    !observation ||
    !["attempting", "retry_scheduled"].includes(observation.kind) ||
    !Number.isFinite(observation.ageMs) ||
    observation.ageMs < 0 ||
    !Number.isFinite(observation.sampledAt) ||
    observation.sampledAt < 0
  )
    return undefined;
  const elapsed = performance.now() - observation.sampledAt;
  if (!Number.isFinite(elapsed) || elapsed < 0) return undefined;
  const seconds = Math.floor((observation.ageMs + elapsed) / 1000);
  const [amount, unit] =
    seconds < 60
      ? ([seconds, "second"] as const)
      : seconds < 3600
        ? ([Math.floor(seconds / 60), "minute"] as const)
        : seconds < 86400
          ? ([Math.floor(seconds / 3600), "hour"] as const)
          : ([Math.floor(seconds / 86400), "day"] as const);
  return new Intl.RelativeTimeFormat(language, { numeric: "always" }).format(
    -amount,
    unit,
  );
}

export function MessageTimes({ message: m }: { message: ChatMessage }) {
  const { t, i18n } = useTranslation();
  const fmt = new Intl.DateTimeFormat(i18n.language, {
    dateStyle: "medium",
    timeStyle: "medium",
  });
  const confirmed = m.fromMe ? m.deliveryTiming?.confirmed_at : m.receivedAt;
  const returned = m.fromMe ? m.deliveryTiming?.receipt_received_at : undefined;
  const valid = (ms?: number): ms is number =>
    typeof ms === "number" &&
    Number.isSafeInteger(ms) &&
    ms > 0 &&
    ms <= 8640000000000000;
  const skew =
    valid(confirmed) &&
    valid(m.wallClock) &&
    (confirmed < m.wallClock || (valid(returned) && returned < confirmed));
  const duration = (ms: number) =>
    "≈ " +
    new Intl.NumberFormat(i18n.language, {
      style: "unit",
      unit: ms >= 60000 ? "minute" : "second",
      maximumFractionDigits: 1,
    }).format(ms / (ms >= 60000 ? 60000 : 1000));
  const rows = [
    [t("message.delivery.sentTime"), m.wallClock],
    [t("message.delivery.officeTime"), m.fromMe ? m.custodyAt : undefined],
    [t("message.delivery.localTime"), !m.fromMe ? m.receivedAt : undefined],
    [
      t("message.delivery.confirmTime"),
      m.fromMe ? m.deliveryTiming?.confirmed_at : undefined,
    ],
    [
      t("message.delivery.replyTime"),
      m.fromMe ? m.deliveryTiming?.receipt_received_at : undefined,
    ],
  ] as const;
  return (
    <dl className="grid gap-1.5">
      {rows.map(([label, ms]) =>
        typeof ms === "number" &&
        Number.isSafeInteger(ms) &&
        ms > 0 &&
        ms <= 8640000000000000 ? (
          <div key={label} className="flex flex-wrap justify-between gap-x-3">
            <dt>{label}</dt>
            <dd className="tabular-nums text-foreground">
              <time dateTime={new Date(ms).toISOString()}>
                {fmt.format(ms)}
              </time>
            </dd>
          </div>
        ) : null,
      )}
      {skew ? (
        <div>
          <dt>{t("message.delivery.skew")}</dt>
        </div>
      ) : (
        valid(confirmed) &&
        valid(m.wallClock) && (
          <>
            {confirmed - m.wallClock >= 1000 && (
              <div className="flex justify-between gap-3">
                <dt>{t("message.delivery.elapsed")}</dt>
                <dd>{duration(confirmed - m.wallClock)}</dd>
              </div>
            )}
            {valid(returned) && returned - confirmed >= 1000 && (
              <div className="flex justify-between gap-3">
                <dt>{t("message.delivery.returnDelay")}</dt>
                <dd>{duration(returned - confirmed)}</dd>
              </div>
            )}
          </>
        )
      )}
    </dl>
  );
}

export function DeliveryDetails({ message }: { message: ChatMessage }) {
  const { t, i18n } = useTranslation();
  const recover = useDeliveryRecovery();
  const custody = message.deliveryCustody;
  const label =
    custody === "recipient_registered_office"
      ? t("message.custody.recipientRegisteredOffice")
      : custody === "post_office"
        ? t("message.custody.postOffice")
        : t(
            message.file
              ? "message.delivery.fileAwaiting"
              : "message.delivery.awaiting",
          );
  const Icon =
    custody === "recipient_registered_office"
      ? Mailbox
      : custody === "post_office"
        ? Inbox
        : Clock;
  return (
    <MessageStatus
      label={label}
      heading={t("message.delivery.detailsTitle")}
      delivery="awaiting"
      deliveryCustody={custody}
      testId="delivery-details"
      icon={<Icon className="h-3 w-3" aria-hidden="true" />}
    >
      {({ close, trigger }) => {
        const age = observationAge(message.deliveryObservation, i18n.language);
        const reason = age ? message.deliveryObservation?.reason : undefined;
        const reasonKey =
          reason === "post_office_disabled"
            ? "postOfficeDisabled"
            : reason === "no_known_route"
              ? "noKnownRoute"
              : reason === "attempt_timed_out"
                ? "attemptTimedOut"
                : undefined;
        return (
          <>
            <MessageTimes message={message} />
            <p>{label}</p>
            <p>
              {age
                ? t(
                    `message.delivery.${message.deliveryObservation?.kind === "attempting" ? "attempted" : "retryScheduled"}`,
                    { age },
                  )
                : t("message.delivery.noDetails")}
            </p>
            {reasonKey && <p>{t(`message.delivery.${reasonKey}`)}</p>}
            <p>{t("message.delivery.automaticRetry")}</p>
            <p>
              {t(
                custody
                  ? "message.custody.postOfficeHelp"
                  : `message.delivery.${message.file ? "awaitingFileHelp" : "help"}`,
              )}
            </p>
            {recover && (
              <button
                type="button"
                className="rounded-sm text-left font-medium text-foreground underline underline-offset-4 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                onClick={() => {
                  close();
                  recover(
                    reason === "post_office_disabled"
                      ? "settings"
                      : "diagnostics",
                    trigger.current,
                  );
                }}
              >
                {t(
                  `message.delivery.${reason === "post_office_disabled" ? "reviewSettings" : "openDiagnostics"}`,
                )}
              </button>
            )}
          </>
        );
      }}
    </MessageStatus>
  );
}
