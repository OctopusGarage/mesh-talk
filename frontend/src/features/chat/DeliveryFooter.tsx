import { animateIndicator } from "@/lib/motion";
import { useLayoutEffect, useRef } from "react";
import { DeliveryDetails, MessageTimes } from "./DeliveryDetails";
import { useAuth } from "@/store/auth";
import {
  Check,
  Clock,
  Copy,
  Inbox,
  Timer,
  UserRound,
  UsersRound,
  Monitor,
  CircleHelp,
} from "lucide-react";
import { MessageStatus } from "./MessageStatus";
import { useChat } from "@/store/chat";
import { useTranslation } from "react-i18next";
import { formatTime } from "@/lib/format";
import type { ChatMessage } from "@/store/chat";

/** Automatic receipt means the card reached its exact target, not download/read. */
export function DeliveryFooter({
  message,
  onRight = message.fromMe,
  isChannel,
  isPersonal = false,
  showTime = true,
}: {
  message: ChatMessage;
  onRight?: boolean;
  isChannel: boolean;
  isPersonal?: boolean;
  showTime?: boolean;
}) {
  const { t } = useTranslation();
  // A different message, conversation or session owns a fresh, closed disclosure.
  const authScope = useAuth((s) => `${s.user?.id ?? ""}:${s.generation}`);
  const chatScope = useChat(
    (s) => `${s.runEpoch}:${s.identityEpoch}:${s.active?.kind}:${s.active?.id}`,
  );
  const detailsKey = `${authScope}:${chatScope}:${message.id}:${message.clientId}`;
  const clock = useChat((state) =>
    message.expiresAtMs == null ? 0 : state.expiryNow,
  );
  const seconds =
    message.expiresAtMs == null
      ? null
      : Math.max(
          0,
          Math.ceil((message.expiresAtMs - Math.max(clock, Date.now())) / 1000),
        );
  const remaining =
    seconds == null
      ? ""
      : `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  const received = message.receivedAt;
  const late =
    !message.fromMe &&
    !message.recalled &&
    received != null &&
    received <= 8640000000000000 &&
    message.wallClock > 0 &&
    received >= message.wallClock &&
    (received - message.wallClock > 300000 ||
      new Date(received).toDateString() !==
        new Date(message.wallClock).toDateString());
  const delayed =
    !message.fromMe &&
    message.arrivalKind === "catch_up" &&
    message.receivedAt !== undefined;
  const receiptDetail = delayed
    ? t("conversation.receivedLocally", {
        time: new Date(message.receivedAt!).toLocaleString(),
      })
    : undefined;
  const delivery =
    message.fromMe &&
    !isChannel &&
    !isPersonal &&
    !message.pending &&
    !message.failed &&
    !message.recalled &&
    !!message.id
      ? message.delivery
      : undefined;
  const receipt = useRef<SVGSVGElement>(null);
  const prior = useRef({ detailsKey, delivery });
  useLayoutEffect(() => {
    const before = prior.current;
    prior.current = { detailsKey, delivery };
    const icon = receipt.current;
    if (
      before.detailsKey !== detailsKey ||
      before.delivery !== "awaiting" ||
      delivery !== "delivered" ||
      !icon
    )
      return;
    return animateIndicator(
      icon,
      [{ clipPath: "inset(0 100% 0 0)" }, { clipPath: "inset(0)" }],
      { duration: 160 },
    );
  }, [detailsKey, delivery]);
  const label = delivery
    ? t(
        `message.delivery.${message.file ? (delivery === "delivered" ? "fileDelivered" : "fileAwaiting") : delivery}`,
      )
    : "";
  const detail = delivery
    ? t(`message.delivery.${message.file ? "fileHelp" : "help"}`)
    : "";
  const custody =
    message.fromMe &&
    isChannel &&
    message.id &&
    !message.pending &&
    !message.failed
      ? message.replicas === undefined && message.postOfficeCopies === undefined
        ? "unknown"
        : Math.min(message.replicas ?? 0, 2) ||
          ((message.postOfficeCopies ?? 0) > 0 ? 1 : 0)
      : undefined;
  const postOfficeOnly =
    (message.replicas ?? 0) === 0 && (message.postOfficeCopies ?? 0) > 0;
  const custodyLabel =
    custody === undefined
      ? ""
      : custody === "unknown"
        ? t("message.custody.unknown")
        : postOfficeOnly
          ? t("message.custody.postOffice")
          : t(
              `message.custody.${custody === 0 ? "local" : custody === 1 ? "one" : "multiple"}`,
            );
  const showSource =
    !message.fromMe &&
    !message.recalled &&
    !message.pending &&
    !message.announcement;
  const source = message.receivedVia ?? "unknown";
  const SourceIcon = {
    sender: UserRound,
    member: UsersRound,
    post_office: Inbox,
    linked_device: Monitor,
    unknown: CircleHelp,
  }[source];
  const saved =
    isPersonal &&
    message.fromMe &&
    !!message.id &&
    !message.pending &&
    !message.failed;
  if (
    seconds === null &&
    !delayed &&
    !showTime &&
    !message.pending &&
    !delivery &&
    custody === undefined &&
    !saved &&
    !showSource
  )
    return null;
  return (
    <div
      className={`mt-1 flex w-full min-w-0 max-w-full flex-wrap items-center gap-x-1 gap-y-0.5 px-1 text-xs tabular-nums text-muted-foreground ${onRight ? "justify-end" : ""}`}
    >
      {seconds !== null && (
        <span
          data-testid="message-expiry"
          title={t("message.expiresIn", { time: remaining })}
          aria-label={t("message.expiresIn", { time: remaining })}
          className="inline-flex items-center gap-1"
        >
          <Timer className="h-3 w-3" aria-hidden="true" />
          <span>{remaining}</span>
        </span>
      )}
      {late && (
        <span data-testid="delayed-message" title={receiptDetail}>
          {delayed
            ? t("conversation.delayedMessage")
            : t("message.delivery.localTime")}{" "}
          {new Date(received).toLocaleString(undefined, {
            ...(new Date(received).toDateString() !==
            new Date(message.wallClock).toDateString()
              ? { dateStyle: "short" }
              : {}),
            timeStyle: "short",
          })}
        </span>
      )}
      {!late && delayed && (
        <span
          title={receiptDetail}
          aria-label={receiptDetail}
          data-testid="delayed-message"
        >
          {t("conversation.delayedMessage")}
        </span>
      )}
      {showTime &&
        (!message.id ||
        message.pending ||
        message.failed ||
        message.recalled ||
        isPersonal ? (
          <span data-testid="message-time">
            {formatTime(message.wallClock)}
          </span>
        ) : (
          <MessageStatus
            key={detailsKey + ":time"}
            label={
              t("message.delivery.info") + " · " + formatTime(message.wallClock)
            }
            heading={t("message.delivery.info")}
            testId="message-info"
            icon={
              <span data-testid="message-time">
                {formatTime(message.wallClock)}
              </span>
            }
          >
            {() => <MessageTimes message={message} />}
          </MessageStatus>
        ))}
      {message.pending && (
        <span role="status" aria-label={t("message.sending")}>
          <Clock className="h-3 w-3" aria-hidden="true" />
        </span>
      )}
      {showSource && (
        <MessageStatus
          key={`${detailsKey}:source:${source}`}
          testId="message-source"
          label={t(`message.source.${source}`)}
          icon={<SourceIcon className="h-3 w-3" aria-hidden="true" />}
        >
          {() => (
            <>
              <MessageTimes message={message} />
              <p>
                {t(
                  source === "unknown"
                    ? "message.source.unknownHelp"
                    : "message.source.help",
                )}
              </p>
            </>
          )}
        </MessageStatus>
      )}
      {saved && (
        <span data-personal-saved>
          {t(message.file ? "personal.fileCardSaved" : "personal.saved")}
        </span>
      )}
      {delivery === "awaiting" && (
        <DeliveryDetails key={detailsKey} message={message} />
      )}
      {delivery === "delivered" && (
        <MessageStatus
          key={`${detailsKey}:delivered`}
          label={label}
          delivery={delivery}
          icon={<Check ref={receipt} className="h-3 w-3" aria-hidden="true" />}
        >
          {() => (
            <>
              <MessageTimes message={message} />
              <p>{detail}</p>
            </>
          )}
        </MessageStatus>
      )}
      {custody !== undefined && (
        <MessageStatus
          key={`${detailsKey}:custody:${custody}:${postOfficeOnly}`}
          label={custodyLabel}
          custody={custody}
          icon={
            postOfficeOnly ? (
              <Inbox className="h-3 w-3" aria-hidden="true" />
            ) : (
              <Copy className="h-3 w-3" aria-hidden="true" />
            )
          }
        >
          {() => (
            <>
              <MessageTimes message={message} />
              <p>
                {t(
                  custody === "unknown"
                    ? "message.custody.unknownHelp"
                    : postOfficeOnly
                      ? "message.custody.postOfficeHelp"
                      : "message.custody.help",
                )}
                {message.file && ` ${t("message.custody.fileRecordHelp")}`}
              </p>
            </>
          )}
        </MessageStatus>
      )}
      {custody !== undefined &&
        !postOfficeOnly &&
        (message.postOfficeCopies ?? 0) > 0 && (
          <MessageStatus
            key={`${detailsKey}:post-office`}
            label={t("message.custody.postOffice")}
            custody={1}
            icon={<Inbox className="h-3 w-3" aria-hidden="true" />}
          >
            {() => (
              <p>
                {t("message.custody.postOfficeHelp")}
                {message.file && ` ${t("message.custody.fileRecordHelp")}`}
              </p>
            )}
          </MessageStatus>
        )}
    </div>
  );
}
