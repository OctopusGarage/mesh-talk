import { decodeCodeBlock } from "@/lib/codeBlock";
import { CodeBlockView } from "./CodeBlockView";
import { createProtectedImageUrl } from "./protectedImage";
import { useEffect, useRef, useState } from "react";
import { LockKeyhole } from "lucide-react";
import { useTranslation } from "react-i18next";
import { chat } from "@/lib/api/chat";
import { isMacOverlay } from "@/lib/platform";
import { useAuth } from "@/store/auth";
import { useAppLock } from "@/store/appLock";
import { captureChatOwnership, useChat } from "@/store/chat";
import type { MessageProtection } from "@/lib/types";
import { createProtectedReveal } from "./protectedReveal";

type ProtectedMessageProps = {
  id: string | null;
  protection: MessageProtection;
  image?: boolean;
  mime?: string;
  expiresAtMs?: number | null;
};

// Never carry plaintext, a preview URL or a verification draft into another
// message when the surrounding history row is reused.
export function ProtectedMessage(props: ProtectedMessageProps) {
  const { id, protection, image = false, mime } = props;
  return (
    <ProtectedMessageBody
      key={JSON.stringify([id, protection, image, mime, props.expiresAtMs])}
      {...props}
    />
  );
}

function ProtectedMessageBody({
  id,
  protection,
  image = false,
  mime,
  expiresAtMs,
}: ProtectedMessageProps) {
  const { t } = useTranslation();
  const [state, setState] = useState({
    text: null as string | null,
    remaining: 0,
    pending: false,
    error: false,
  });
  const [available, setAvailable] = useState(false);
  const expired = useChat(
    (s) =>
      expiresAtMs != null && Math.max(Date.now(), s.expiryNow) >= expiresAtMs,
  );
  const [expiredOnOpen, setExpiredOnOpen] = useState(false);
  const expiryNotice = useRef<HTMLParagraphElement>(null);
  const hadFocus = useRef(false);
  const [password, setPassword] = useState("");
  const [verifying, setVerifying] = useState(false);
  const controller = useRef<ReturnType<typeof createProtectedReveal> | null>(
    null,
  );
  const passwordRef = useRef("");
  const sender = useRef(Symbol());
  const action = useRef<HTMLButtonElement>(null);
  const verificationForm = useRef<HTMLFormElement>(null);
  const restore = useRef(false);
  useEffect(() => {
    if (verifying || state.pending || !restore.current) return;
    restore.current = false;
    if (document.hasFocus() && document.activeElement === document.body)
      action.current?.focus({ preventScroll: true });
  }, [verifying, state.pending, state.text, state.error]);
  const needsPassword = protection === "authenticate" && !isMacOverlay();
  useEffect(() => {
    const lease = captureChatOwnership();
    const conversation = useChat.getState().active;
    if (!lease.owner || !conversation || !id) {
      setAvailable(false);
      return;
    }
    let mounted = true;
    const current = () =>
      mounted &&
      lease.current() &&
      !useAppLock.getState().locked &&
      useChat.getState().active?.id === conversation.id &&
      useChat.getState().active?.kind === conversation.kind;
    const instance = createProtectedReveal({
      expiresAtMs,
      nativeAuthentication: protection === "authenticate" && isMacOverlay(),
      current,
      foreground: () =>
        document.visibilityState === "visible" && document.hasFocus(),
      reveal: (signal) => {
        const secret = passwordRef.current;
        passwordRef.current = "";
        setPassword("");
        const reference = {
          kind: conversation.kind,
          target: conversation.id,
          message_id: id,
        };
        return image
          ? chat
              .revealImage(lease.owner!, reference, secret || undefined)
              .then(async (bytes) => ({
                text: await createProtectedImageUrl(
                  bytes,
                  mime || "image/png",
                  signal,
                ),
                visible_for_ms: 30000,
              }))
          : chat.revealMessage(lease.owner!, reference, secret || undefined);
      },
      disposeBody: image ? (url) => URL.revokeObjectURL(url) : undefined,
      changed: (next) => {
        if (!mounted) return;
        if (
          !next.text &&
          action.current &&
          document.activeElement === action.current
        )
          restore.current = true;
        setState(next);
      },
    });
    controller.current = instance;
    let valid = current();
    setAvailable(valid);
    const check = () => {
      const next = current();
      if (valid === next) return;
      valid = next;
      setAvailable(valid);
      if (!valid) {
        instance.hide();
        setVerifying(false);
        setPassword("");
        passwordRef.current = "";
      }
    };
    const subscriptions = [
      useChat.subscribe(check),
      useAuth.subscribe(check),
      useAppLock.subscribe(check),
    ];
    let returnAfterBlur = false;
    const blur = () => {
      if (verificationForm.current?.contains(document.activeElement))
        returnAfterBlur = true;
      instance.blur();
      setVerifying(false);
      setPassword("");
      passwordRef.current = "";
    };
    const focus = () => {
      instance.focus();
      if (!returnAfterBlur) return;
      returnAfterBlur = false;
      if (document.activeElement === document.body)
        action.current?.focus({ preventScroll: true });
    };
    const anotherReveal = (event: Event) => {
      if (event instanceof CustomEvent && event.detail === sender.current)
        return;
      returnAfterBlur = false;
      restore.current = false;
      instance.hide();
      setPassword("");
      passwordRef.current = "";
      setVerifying(false);
    };
    window.addEventListener("protected-message-reveal", anotherReveal);
    const visibility = () => {
      if (document.visibilityState !== "visible") {
        instance.hide();
        setPassword("");
        passwordRef.current = "";
        setVerifying(false);
      }
    };
    window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      mounted = false;
      instance.hide();
      controller.current = null;
      passwordRef.current = "";
      subscriptions.forEach((unsubscribe) => unsubscribe());
      window.removeEventListener("protected-message-reveal", anotherReveal);
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [id, protection, image, mime, expiresAtMs]);
  const codeBlock =
    state.text === null || image ? null : decodeCodeBlock(state.text);
  useEffect(() => {
    if (!expired && !expiredOnOpen) return;
    restore.current = false;
    controller.current?.hide();
    setVerifying(false);
    passwordRef.current = "";
    setPassword("");
    if (
      hadFocus.current &&
      document.activeElement === document.body &&
      document.hasFocus()
    )
      expiryNotice.current?.focus({ preventScroll: true });
  }, [expired, expiredOnOpen]);
  const cancelVerification = () => {
    restore.current = true;
    setVerifying(false);
    setPassword("");
    passwordRef.current = "";
    controller.current?.hide();
  };
  const checkExpiry = () => {
    if (expiresAtMs == null || expiresAtMs > Date.now()) return false;
    cancelVerification();
    setExpiredOnOpen(true);
    return true;
  };
  const reveal = () => {
    if (checkExpiry()) return;
    restore.current = true;
    window.dispatchEvent(
      new CustomEvent("protected-message-reveal", { detail: sender.current }),
    );
    setVerifying(false);
    void controller.current?.reveal();
  };
  return (
    <div
      data-testid="protected-message"
      onFocusCapture={() => {
        hadFocus.current = true;
      }}
      onBlurCapture={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget))
          hadFocus.current = false;
      }}
      className="min-w-0 max-w-full space-y-2"
      onCopy={(event) => event.preventDefault()}
      onCut={(event) => event.preventDefault()}
    >
      <div className="flex items-center gap-2 text-xs">
        <LockKeyhole aria-hidden="true" className="h-3.5 w-3.5" />
        {t("protectedMessage.label")}
      </div>
      {expired || expiredOnOpen ? (
        <p ref={expiryNotice} tabIndex={-1} role="status">
          {t("protectedMessage.expired")}
        </p>
      ) : state.text !== null ? (
        <>
          <div
            data-testid="protected-message-body"
            className="select-none whitespace-pre-wrap [overflow-wrap:anywhere]"
          >
            {image ? (
              <img
                key={state.text}
                src={state.text}
                onError={(event) =>
                  controller.current?.decodeFailed(event.currentTarget.src)
                }
                alt={t("protectedMessage.image")}
                draggable={false}
                className="max-h-80 max-w-full object-contain"
              />
            ) : codeBlock ? (
              <CodeBlockView block={codeBlock} />
            ) : (
              state.text
            )}
          </div>
          <div className="flex items-center justify-between gap-4 text-xs">
            <span className="tabular-nums">
              {t("protectedMessage.remaining", { count: state.remaining })}
            </span>
            <button
              type="button"
              ref={action}
              onClick={() => controller.current?.hide()}
              className="rounded underline underline-offset-2"
            >
              {t("protectedMessage.hide")}
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="text-xs">{t("protectedMessage.duration")}</p>
          {verifying ? (
            <form
              ref={verificationForm}
              onKeyDown={(event) => {
                if (event.key !== "Escape" || event.nativeEvent.isComposing)
                  return;
                event.preventDefault();
                event.stopPropagation();
                cancelVerification();
              }}
              onSubmit={(event) => {
                event.preventDefault();
                reveal();
              }}
              className="flex flex-wrap gap-2"
            >
              <input
                autoFocus
                type="password"
                autoComplete="current-password"
                aria-label={t("login.password")}
                value={password}
                onChange={(event) => {
                  setPassword(event.target.value);
                  passwordRef.current = event.target.value;
                }}
                className="min-w-0 rounded-md border border-input bg-background px-2 py-1 text-sm"
              />
              <button
                type="submit"
                disabled={!password}
                className="rounded px-2 py-1 underline disabled:opacity-50"
              >
                {t("protectedMessage.verify")}
              </button>
              <button
                type="button"
                onClick={cancelVerification}
                className="rounded px-2 py-1"
              >
                {t("common.cancel")}
              </button>
            </form>
          ) : (
            <button
              type="button"
              ref={action}
              disabled={!available || !id || state.pending}
              onClick={() => {
                if (!checkExpiry()) {
                  if (needsPassword) setVerifying(true);
                  else reveal();
                }
              }}
              className="rounded-md border border-border px-3 py-1.5 text-sm hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
            >
              {state.pending
                ? t("protectedMessage.opening")
                : t(
                    protection === "authenticate"
                      ? "protectedMessage.verify"
                      : "protectedMessage.open",
                  )}
            </button>
          )}
          {(!available || !id) && (
            <p role="status" className="text-xs">
              {t("protectedMessage.unavailable")}
            </p>
          )}
          {state.error && (
            <p role="alert" className="text-xs text-destructive">
              {t("protectedMessage.failed")}
            </p>
          )}
        </>
      )}
    </div>
  );
}
