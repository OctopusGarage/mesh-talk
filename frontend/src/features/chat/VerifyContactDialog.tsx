import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { ControlHint } from "@/components/ui/control-hint";
import { captureRuntimeOwner } from "@/store/ownership";
import { AccountProfilePanel } from "./AccountProfilePanel";
import { AccountBindingRecovery } from "./AccountBindingRecovery";
import { displayIdentity } from "@/lib/displayIdentity";
import { useEffect, useRef, useState } from "react";
import { motion } from "framer-motion";
import {
  ShieldCheck,
  ShieldAlert,
  ShieldQuestion,
  Loader2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { IdentityCrest, SafetyNumber } from "@/components/identity";
import { chat } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import { rosterProjection } from "@/lib/rosterProjection";
import { fadeSlideUp, useMotionOK } from "@/lib/motion";
import { useChat } from "@/store/chat";
import { useAuth } from "@/store/auth";
import { OFFLINE, presenceStatus, usePresence } from "@/store/presence";
import type { SafetyNumber as SafetyNumberInfo, TrustInfo } from "@/lib/types";

/**
 * Contact verification / safety-number UI — the trust centerpiece. A contact is identified
 * by its account id; its current device fingerprint comes from the discovery roster. We
 * present the contact as a large IdentityCrest, the fingerprint as a readable SafetyNumber
 * (grouped mono digits + a word sequence) compared out-of-band, a "Mark as verified"
 * action, a confident verified state, and a loud-but-elegant warning if a known contact's
 * fingerprint changed since first contact.
 *
 * This is pure trust UX over the existing fingerprints — no crypto changes.
 */
export function VerifyContactDialog({
  accountId,
  name,
  actions,
}: {
  actions?: (trigger: React.ReactNode) => React.ReactNode;
  accountId: string;
  name: string;
}) {
  const { t } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const sessionGeneration = useAuth((s) => s.generation);
  const requestGeneration = useRef(0);
  const [trustFailed, setTrustFailed] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const motionOK = useMotionOK();
  // The closed trigger still needs the current fingerprint for its trust badge.
  const fingerprint = useChat(
    (s) =>
      rosterProjection(s.peers).contactForAccount(accountId)?.user_id ?? "",
  );
  const [open, setOpen] = useState(false);
  const status = usePresence((s) =>
    open ? presenceStatus(s.map[accountId] ?? OFFLINE) : undefined,
  );
  const [trustState, setTrustState] = useState<{
    owner: string;
    sessionGeneration: number;
    accountId: string;
    fingerprint: string;
    value: TrustInfo;
  } | null>(null);
  const [safetyState, setSafetyState] = useState<{
    owner: string;
    sessionGeneration: number;
    fingerprint: string;
    value: SafetyNumberInfo;
  } | null>(null);
  const trust =
    trustState !== null &&
    trustState.owner === owner &&
    trustState.sessionGeneration === sessionGeneration &&
    trustState?.accountId === accountId &&
    trustState.fingerprint === fingerprint
      ? trustState.value
      : null;
  const sn =
    safetyState !== null &&
    safetyState.owner === owner &&
    safetyState.sessionGeneration === sessionGeneration &&
    safetyState.fingerprint === fingerprint
      ? safetyState.value
      : null;
  const [busy, setBusy] = useState(false);
  const writing = useRef(false);
  const [err, setErr] = useState<string | null>(null);

  // Load persisted trust history even when the contact has no current device (and refresh
  // when the dialog opens), so the header shield reflects an already-verified contact
  // WITHOUT having to open the dialog first. (`open` is a dep only to refresh on open.)
  useEffect(() => {
    if (!owner || writing.current) return;
    const lease = captureRuntimeOwner();
    let active = true;
    const current = () => active && lease.current();
    setTrustFailed(false);
    if (open) setTrustState(null);
    void chat
      .getTrust(owner, accountId, fingerprint)
      .then((tr) => {
        if (current())
          setTrustState({
            owner,
            sessionGeneration,
            accountId,
            fingerprint,
            value: tr,
          });
      })
      .catch(() => {
        if (!current()) return;
        setTrustState(null);
        setTrustFailed(true);
      });
    return () => {
      active = false;
    };
  }, [owner, sessionGeneration, accountId, fingerprint, open, refresh]);

  // The safety number is only shown inside the open dialog, so fetch it lazily.
  useEffect(() => {
    setSafetyState(null);
    if (!open || !fingerprint || !owner) return;
    const lease = captureRuntimeOwner();
    let active = true;
    setErr(null);
    void chat
      .safetyNumber(fingerprint)
      .then((s) => {
        if (active && lease.current())
          setSafetyState({ owner, sessionGeneration, fingerprint, value: s });
      })
      .catch((e) => {
        if (active && lease.current()) setErr(errorMessage(e));
      });
    return () => {
      active = false;
    };
  }, [open, owner, sessionGeneration, accountId, fingerprint, refresh]);

  useEffect(() => {
    const epoch = ++requestGeneration.current;
    setBusy(false);
    setErr(null);
    return () => {
      writing.current = false;
      requestGeneration.current = epoch + 1;
    };
  }, [owner, sessionGeneration, accountId, fingerprint]);
  const verify = async () => {
    const lease = captureRuntimeOwner();
    const epoch = requestGeneration.current;
    const current = () =>
      lease.current() && epoch === requestGeneration.current;
    if (!fingerprint || !sn || !trust || busy || !owner) return;
    // The write owns the readback across close and reopen for this contact.
    writing.current = true;
    setBusy(true);
    setErr(null);
    try {
      await chat.markVerified(owner, accountId, fingerprint);
      if (!current()) return;
      setTrustState(null);
      setTrustFailed(true);
      const value = await chat.getTrust(owner, accountId, fingerprint);
      if (!current()) return;
      setTrustFailed(false);
      setTrustState({
        owner,
        sessionGeneration,
        accountId,
        fingerprint,
        value,
      });
    } catch (e) {
      if (current()) setErr(errorMessage(e));
    } finally {
      if (current()) {
        writing.current = false;
        setBusy(false);
      }
    }
  };

  const verified = trust?.verified ?? false;
  const changed = trust?.fingerprint_changed ?? false;
  const trusted = verified && !changed;
  const trustLabel = changed
    ? t("verify.changedTitle")
    : trusted
      ? t("verify.verified")
      : t("verify.title");

  const trigger = (
    <ControlHint content={trustLabel}>
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          data-testid="verify-trigger"
          data-trust={
            trustFailed
              ? "unknown"
              : changed
                ? "changed"
                : verified
                  ? "verified"
                  : "unverified"
          }
          aria-label={trustLabel}
          size={changed ? "default" : actions ? "sm" : "icon"}
          className={changed ? "gap-1.5 px-2.5" : undefined}
        >
          {changed ? (
            <ShieldAlert className="h-4 w-4 text-destructive" />
          ) : verified ? (
            <ShieldCheck className="h-4 w-4 text-verified" />
          ) : (
            <ShieldQuestion className="h-4 w-4" />
          )}
          {actions && !changed && trustLabel}
          {changed && (
            <span className="text-xs font-medium">{t("verify.reverify")}</span>
          )}
        </Button>
      </DialogTrigger>
    </ControlHint>
  );
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {(!actions || changed) && trigger}
      {actions?.(changed ? null : trigger)}
      <DialogContent
        frame="panel"
        className="max-sm:h-[85dvh]"
        data-testid="verify-dialog"
      >
        <DialogHeader>
          <DialogTitle>{t("verify.title")}</DialogTitle>
          <DialogDescription>
            {t("verify.description", { name })}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          {/* The contact, rendered with the large crest. Keyed by the account id (the
              stable contact identity used elsewhere) so a custom photo set here shows for
              this contact everywhere; the glyph here doubles as a set/remove-photo affordance. */}
          <IdentityCrest
            id={accountId}
            name={name}
            verified={trusted}
            status={status}
            variant="large"
            editAvatarId={accountId}
            editAvatarLabel={t("avatar.editContact", { name })}
          />

          {/* Trust state banner. */}
          {changed ? (
            <div className="flex items-start gap-2.5 rounded-lg border border-destructive/50 bg-destructive/10 p-3 text-sm text-destructive">
              <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
              <div className="space-y-0.5">
                <p className="font-display font-semibold">
                  {t("verify.changedTitle")}
                </p>
                <p className="text-xs leading-relaxed text-destructive">
                  {t("verify.changedDesc")}
                </p>
              </div>
            </div>
          ) : trusted ? (
            <div
              role="status"
              data-testid="verify-verified-banner"
              className="flex items-center gap-2 rounded-lg border border-verified/40 bg-verified/10 px-3 py-2 text-sm font-medium text-verified"
            >
              <ShieldCheck className="verified-mark h-4 w-4 shrink-0" />
              {t("verify.verifiedBanner", { name })}
            </div>
          ) : (
            <div className="flex items-start gap-2.5 rounded-lg border bg-muted/40 px-3 py-2 text-sm text-muted-foreground">
              <ShieldQuestion className="mt-0.5 h-4 w-4 shrink-0 text-signal" />
              <p className="leading-relaxed">{t("verify.prompt")}</p>
            </div>
          )}

          {!fingerprint && (
            <p className="text-sm text-muted-foreground">
              {t("verify.offline")}
            </p>
          )}

          {sn && fingerprint && (
            <motion.div
              initial={motionOK ? "hidden" : false}
              animate="visible"
              variants={fadeSlideUp}
              className="space-y-2"
            >
              <p className="text-[12px] font-semibold text-muted-foreground">
                {t("verify.safetyNumber")}
              </p>
              <SafetyNumber
                value={sn.grouped}
                words={sn.words}
                verified={trusted}
              />
            </motion.div>
          )}

          {trustFailed && !busy && (
            <p role="alert">
              {t("verify.unavailable")}{" "}
              <Button
                variant="outline"
                onClick={() => setRefresh((n) => n + 1)}
              >
                {t("common.retry")}
              </Button>
            </p>
          )}
          {err && (
            <p
              role="alert"
              className="text-sm text-destructive [overflow-wrap:anywhere]"
            >
              {err}
              {!sn && !trustFailed && (
                <Button
                  variant="outline"
                  onClick={() => setRefresh((n) => n + 1)}
                >
                  {t("common.retry")}
                </Button>
              )}
            </p>
          )}

          {trust && (
            <details className="text-sm">
              <DisclosureSummary className="cursor-pointer py-1 font-medium">
                {t("verify.privateHistory")}
              </DisclosureSummary>
              <div className="mt-2 space-y-2 text-xs text-muted-foreground">
                <p>{t("verify.privateHistoryHint")}</p>
                <p>
                  {t("verify.firstSeen", {
                    date:
                      trust.first_seen_at_ms == null
                        ? t("verify.unknown")
                        : new Date(trust.first_seen_at_ms).toLocaleString(),
                  })}
                </p>
                {trust.device_changes?.map((change, index) => (
                  <div key={index} className="space-y-1 border-t pt-2">
                    <p>{new Date(change.observed_at_ms).toLocaleString()}</p>
                    <p className="break-all font-mono">
                      {t("verify.previousFingerprint", {
                        fingerprint: change.previous_fingerprint,
                      })}
                    </p>
                    <p className="break-all font-mono">
                      {t("verify.currentFingerprint", {
                        fingerprint: change.current_fingerprint,
                      })}
                    </p>
                  </div>
                ))}
                {!trust.device_changes?.length && (
                  <p>{t("verify.noDeviceChanges")}</p>
                )}
              </div>
            </details>
          )}

          {open && (
            <AccountBindingRecovery
              key={`binding:${owner}:${accountId}`}
              accountId={accountId}
              onOpenAccount={(currentAccountId) => {
                const state = useChat.getState();
                const identity = displayIdentity({
                  accountId: currentAccountId,
                  accounts: state.accounts,
                  peers: state.peers,
                  favorites: state.favorites,
                });
                setOpen(false);
                void state.open({
                  kind: "account",
                  id: currentAccountId,
                  name: identity.name,
                });
              }}
            />
          )}
          {open && (
            <AccountProfilePanel
              key={`${owner}:${accountId}`}
              accountId={accountId}
            />
          )}

          <p className="text-xs text-muted-foreground">{t("moments.verify")}</p>
          <div className="flex justify-end">
            <Button
              data-testid="verify-mark-button"
              variant={changed ? "destructive" : "default"}
              disabled={!fingerprint || !sn || !trust || busy}
              onClick={verify}
            >
              {busy && <Loader2 className="h-4 w-4 animate-spin" />}
              {trusted ? t("verify.reverify") : t("verify.markVerified")}
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
