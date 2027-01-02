import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, Monitor, RefreshCw, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { PairingCodeInput } from "./PairingCodeInput";
import { pairingCode } from "@/lib/linkedDevices/pairingCode";
import { Label } from "@/components/ui/label";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { auth, type EnrollmentSourceInfo } from "@/lib/api/auth";
import { errorKind } from "@/lib/error";
import { shortId } from "@/lib/format";
import { useAuth } from "@/store/auth";

interface EnrollmentAttempt {
  id: string | null;
  active: boolean;
  scanning: boolean;
  completing: boolean;
  retired: boolean;
  operation?: number;
  pendingStops?: number;
  rechecked?: boolean;
  stopRequested?: boolean;
  discardWhenReady?: boolean;
  expired?: boolean;
}

/** Enroll a new device without first creating an unrelated local account. */
export function DeviceEnrollmentDialog({
  onSignIn,
}: {
  onSignIn?: (name?: string) => void;
}) {
  const { t } = useTranslation();
  const { loading, enrollAfterLogout } = useAuth();
  const translate = useRef(t);
  useEffect(() => {
    translate.current = t;
  }, [t]);
  const [open, setOpen] = useState(enrollAfterLogout);
  useEffect(() => {
    if (enrollAfterLogout) useAuth.setState({ enrollAfterLogout: false });
  }, [enrollAfterLogout]);
  const [signIn, setSignIn] = useState<
    "conflict" | "saved" | "local" | "changed"
  >();
  const [verification, setVerification] = useState<"required" | "invalid">();
  const [proof, setProof] = useState("");
  const returnToLogin = useRef<"username" | "password" | null>(null);
  const back = useRef<HTMLButtonElement>(null);
  const [restart, setRestart] = useState(0);
  const [phase, setPhase] = useState<
    "starting" | "scanning" | "idle" | "linking"
  >("starting");
  const [sources, setSources] = useState<EnrollmentSourceInfo[]>([]);
  const [sourceId, setSourceId] = useState("");
  const [targets, setTargets] = useState("");
  const retryAddresses = useRef<string[]>([]);
  const correctAddress = useRef(false);
  const address = useRef<HTMLInputElement>(null);
  const findDevices = useRef<HTMLButtonElement>(null);
  const scanOrigin = useRef<Element | null>(null);
  const [cancelFailed, setCancelFailed] = useState(false);
  const [recovery, setRecovery] = useState<
    "slow" | "checking" | "unknown" | "unanswered" | "stalled"
  >();
  const [code, setCode] = useState("");
  const [consent, setConsent] = useState(false);
  // Only a retry for the same signed account can reuse this choice.
  const [historyAccount, setHistoryAccount] = useState<string>();
  const [error, setError] = useState<string | null>(null);
  const [diagnostic, setDiagnostic] = useState<string>();
  const attempt = useRef<EnrollmentAttempt | null>(null);
  const previousBegin = useRef<Promise<void>>(Promise.resolve());
  const current = (flow: EnrollmentAttempt) =>
    flow.active && attempt.current === flow;
  const scanFailure = useCallback((cause: unknown) => {
    const kind = errorKind(cause);
    correctAddress.current = kind === "invalid-input" || kind === "validation";
    return translate.current(
      correctAddress.current
        ? "deviceEnrollment.addressHint"
        : "deviceEnrollment.scanFailed",
    );
  }, []);

  const probe = useCallback(
    async (flow: EnrollmentAttempt, addresses: string[]) => {
      if (!current(flow) || !flow.id || flow.scanning || flow.completing)
        return;
      flow.scanning = true;
      setPhase("scanning");
      setDiagnostic(undefined);
      setError(null);
      setSources([]);
      setSourceId("");
      setCode("");
      setConsent(false);
      try {
        const found = await auth.probeDeviceEnrollment(flow.id, addresses);
        if (!current(flow)) return;
        setSources(found);
        // Show the sole returning source. Code and device confirmation are still required.
        if (found.length === 1 && found[0].local_login) {
          setHistoryAccount(undefined);
          setSourceId(found[0].id);
        }
      } catch (cause) {
        if (!current(flow)) return;
        flow.expired = errorKind(cause) === "authorization";
        setError(
          flow.expired
            ? translate.current("deviceEnrollment.expired")
            : scanFailure(cause),
        );
      } finally {
        flow.scanning = false;
        if (current(flow)) setPhase("idle");
      }
    },
    [scanFailure],
  );

  useEffect(() => {
    if (!open) return;
    const flow: EnrollmentAttempt = {
      id: null,
      active: true,
      scanning: false,
      completing: false,
      retired: false,
    };
    attempt.current = flow;
    setPhase("starting");
    setSources([]);
    setSourceId("");
    setConsent(false);
    setError(null);
    // Begin replaces the native ticket, so serialize begins. Cancellation
    // matches an exact ticket and must never hold a new attempt hostage.
    const started = previousBegin.current.then(() =>
      current(flow) ? auth.beginDeviceEnrollment() : null,
    );
    void started
      .then(async (ticket) => {
        if (!ticket || !current(flow)) return;
        setCancelFailed(false);
        flow.id = ticket.id;
        await probe(flow, retryAddresses.current);
      })
      .catch((cause) => {
        if (current(flow)) {
          setPhase("idle");
          setError(scanFailure(cause));
        }
      });
    return () => {
      flow.active = false;
      previousBegin.current = started.then(
        (ticket) => {
          if (!ticket || flow.retired || flow.stopRequested) return;
          void auth.cancelDeviceEnrollment(ticket.id).catch(() => {
            if (attempt.current === flow) setCancelFailed(true);
          });
        },
        () => {},
      );
    };
  }, [open, restart, probe, scanFailure]);

  const distinctPrefixes = new Set(
    sources.map((source) => shortId(source.device_id)),
  );
  const selected = sources.find((source) => source.id === sourceId);
  const local = selected?.local_login;
  const includeHistory =
    !!selected && !local && historyAccount === selected.account_id;
  const ambiguous = local?.name === null;
  const sourceIdentity = selected && (
    <p className="space-y-0.5 text-xs text-muted-foreground">
      <span className="block text-foreground">
        {t("memberProfile.deviceId")}{" "}
        <bdi
          className="select-text break-all font-mono font-semibold"
          data-testid="enrollment-source-device"
        >
          {selected.device_id}
        </bdi>
      </span>
      {t("linkDevice.sourceAccount")}
      <code
        dir="ltr"
        data-testid="enrollment-source-account"
        className="block select-text break-all text-foreground"
      >
        {selected.account_id}
      </code>
    </p>
  );
  const busy = phase !== "idle";
  const publishing = phase === "linking";
  const normalizedCode = pairingCode(code);
  useEffect(() => {
    if (!open || busy) return;
    const origin = scanOrigin.current;
    scanOrigin.current = null;
    const restore =
      document.activeElement === origin ||
      document.activeElement === document.body ||
      document.activeElement ===
        findDevices.current?.closest('[role="dialog"]') ||
      (!origin &&
        !findDevices.current
          ?.closest('[role="dialog"]')
          ?.contains(document.activeElement));
    if (verification) {
      document.getElementById("enrollment-proof")?.focus();
      return;
    }
    if (signIn) {
      back.current?.focus();
      return;
    }
    if (!error && origin && restore) {
      if (sources.length) document.getElementById("enrollment-source")?.focus();
      else findDevices.current?.focus();
    } else if (error && correctAddress.current) {
      correctAddress.current = false;
      const panel = address.current?.closest("details");
      if (panel) panel.open = true;
      if (restore) address.current?.focus();
    } else if (error && (attempt.current?.expired || !selected) && restore)
      findDevices.current?.focus();
    else if (error && selected && restore) {
      if (
        diagnostic === "link-no-direct-route" ||
        diagnostic === "link-connection"
      ) {
        const panel = address.current?.closest("details");
        if (panel) panel.open = true;
        panel?.querySelector("summary")?.focus();
      } else document.getElementById("enrollment-code")?.focus();
    }
  }, [open, busy, error, sources, selected, signIn, diagnostic, verification]);
  // This timer exposes a recovery action only. A timeout never authorizes
  // a retry or marks an enrollment as cancelled.
  useEffect(() => {
    if (!open || !publishing) return;
    const timer = window.setTimeout(() => setRecovery("slow"), 30_000);
    return () => window.clearTimeout(timer);
  }, [open, publishing, verification]);
  useEffect(() => {
    if (!open || !publishing || recovery !== "checking") return;
    // Explain recovery without releasing the pending native request.
    const timer = window.setTimeout(
      () => setRecovery(attempt.current?.rechecked ? "stalled" : "unanswered"),
      10_000,
    );
    return () => window.clearTimeout(timer);
  }, [open, publishing, recovery]);
  const discardFactor = (flow: EnrollmentAttempt) => {
    if (!flow.id) return;
    // A withdrawal may have run before the native challenge existed.
    // Retire that exact challenge too, keeping at most two calls in flight.
    if ((flow.pendingStops ?? 0) >= 2) {
      flow.discardWhenReady = true;
      return;
    }
    void auth.cancelDeviceEnrollment(flow.id).catch(() => {
      if (current(flow)) setCancelFailed(true);
    });
  };
  const stopTransfer = async () => {
    const flow = attempt.current;
    if (!flow?.id || !flow.completing || !current(flow)) return;
    const operation = flow.operation;
    // A stalled IPC may be rechecked once, only on explicit request, with
    // the same idempotent withdrawal. Either positive reply is authoritative.
    if (flow.pendingStops) {
      if (recovery !== "unanswered" || flow.rechecked) return;
      flow.rechecked = true;
    }
    flow.pendingStops = (flow.pendingStops ?? 0) + 1;
    flow.stopRequested = true;
    setRecovery("checking");
    const stopped = await auth
      .cancelDeviceEnrollment(flow.id)
      .catch(() => false);
    flow.pendingStops--;
    if (flow.discardWhenReady) {
      flow.discardWhenReady = false;
      discardFactor(flow);
      return;
    }
    if (!current(flow) || !flow.completing || flow.operation !== operation)
      return;
    const state = useAuth.getState();
    if (state.operation !== flow.operation || !state.loading || state.user)
      return;
    if (stopped !== true) {
      if (!flow.pendingStops) {
        flow.rechecked = false;
        setRecovery("unknown");
      }
      return;
    }
    // Fence the old IPC reply before releasing sign-in. The native owner
    // confirmed this exact ticket cannot publish, even if the peer granted it.
    flow.retired = true;
    flow.active = false;
    useAuth.setState({
      operation: state.operation + 1,
      generation: state.generation + 1,
      loading: false,
    });
    setTargets("");
    setCode("");
    setConsent(false);
    setSources([]);
    returnToLogin.current = "username";
    onSignIn?.();
    setOpen(false);
  };
  const link = async () => {
    const flow = attempt.current;
    if (
      signIn ||
      !flow ||
      !current(flow) ||
      !flow.id ||
      flow.stopRequested ||
      flow.expired ||
      flow.completing ||
      flow.scanning ||
      !selected ||
      ambiguous ||
      (verification ? !proof.trim() : !consent || !normalizedCode)
    )
      return;
    scanOrigin.current = document.activeElement;
    let challenged = false;
    flow.completing = true;
    setRecovery(undefined);
    setPhase("linking");
    setDiagnostic(undefined);
    setError(null);
    try {
      const request = useAuth.getState().enrollDevice(
        flow.id,
        selected.id,
        verification ? "" : normalizedCode!,
        verification || local ? false : includeHistory,
        (cause) => {
          if (!current(flow)) return;
          const kind = errorKind(cause);
          setProof("");
          if (
            kind === "link-verification-required" ||
            kind === "link-verification-invalid"
          ) {
            challenged = true;
            // A negative stop reply can mean publication already won
            // and removed the challenge. Never offer proof after a stop,
            // regardless of the order of the two native replies.
            if (flow.stopRequested) {
              flow.retired = true;
              discardFactor(flow);
              setVerification(undefined);
              setSignIn("saved");
              return;
            }
            setVerification(
              kind === "link-verification-invalid" ? "invalid" : "required",
            );
            return;
          }
          setVerification(undefined);
          // Both paths have a local account by the time a challenge
          // starts. A terminal failure must never resend a spent code.
          if (verification) {
            flow.retired = true;
            setSignIn("saved");
            return;
          }
          if (kind === "link-login-changed") {
            flow.retired = true;
            setSignIn("changed");
            return;
          }
          if (kind === "link-already-local") {
            setSignIn("local");
            return;
          }
          if (
            kind === "link-sign-in-required" ||
            kind === "link-login-conflict"
          ) {
            flow.retired = kind === "link-sign-in-required";
            setSignIn(flow.retired ? "saved" : "conflict");
            return;
          }
          if (kind === "authorization") {
            flow.expired = true;
            setSources([]);
            setSourceId("");
            setError(translate.current("deviceEnrollment.expired"));
            return;
          }
          // Diagnostics are limited to known failure categories. A native
          // message can contain raw addresses or sensitive request data.
          const messages: Record<string, string> = {
            "link-connection": "linkDevice.connectionFailed",
            "link-no-direct-route": "linkDevice.noDirectRoute",
            "link-timeout": "linkDevice.responseTimedOut",
            "link-rejected": "linkDevice.requestClosed",
            // A closed exchange can mean an incorrect or expired code as
            // well as an older peer. Do not diagnose a version from it.
            "link-upgrade-required": "deviceEnrollment.unverified",
            "link-protocol": "linkDevice.invalidResponse",
          };
          if (kind && Object.prototype.hasOwnProperty.call(messages, kind)) {
            setError(translate.current(messages[kind]));
            setDiagnostic(kind);
          } else {
            setError(
              translate.current(
                kind === "storage-full"
                  ? "files.storageFull"
                  : "deviceEnrollment.failed",
              ),
            );
          }
        },
        verification ? proof.trim() : undefined,
      );
      setProof("");
      flow.operation = useAuth.getState().operation;
      const accepted = await request;
      if (accepted) {
        flow.retired = true;
        if (current(flow)) {
          setTargets("");
          setCode("");
          setOpen(false);
        }
      } else if (current(flow)) {
        setCode("");
        setConsent(false);
        if (challenged) return;
        if (flow.stopRequested) {
          // The native stop targets the whole ticket, even if its IPC reply
          // arrives after this failure. Reprobe under a new ticket on retry.
          flow.expired = true;
          setSources([]);
          setSourceId("");
          setDiagnostic(undefined);
          setError(translate.current("deviceEnrollment.expired"));
        } else {
          setError(
            (previous) =>
              previous || translate.current("deviceEnrollment.failed"),
          );
        }
      }
    } finally {
      flow.completing = false;
      if (current(flow)) setPhase("idle");
    }
  };
  const scan = () => {
    const flow = attempt.current;
    if (!flow || !current(flow) || busy) return;
    scanOrigin.current = document.activeElement;
    if (!flow.id || flow.expired) {
      retryAddresses.current = targets.split(/[\s,]+/).filter(Boolean);
      setRestart((value) => value + 1);
    } else {
      void probe(flow, targets.split(/[\s,]+/).filter(Boolean));
    }
  };
  const changeOpen = (next: boolean, resume = false) => {
    if (!next && attempt.current?.completing) return;
    if (!next) {
      scanOrigin.current = null;
      correctAddress.current = false;
      setProof("");
      if (verification && !local) {
        const flow = attempt.current;
        if (flow?.id && !flow.retired) {
          flow.retired = true;
          discardFactor(flow);
        }
        setVerification(undefined);
        setSignIn("saved");
        return;
      }
      if (signIn || resume || verification) {
        const name = resume ? local?.name : undefined;
        returnToLogin.current = name ? "password" : "username";
        onSignIn?.(name ?? undefined);
      }
      setTargets("");
      setCode("");
      setSources([]);
      setHistoryAccount(undefined);
      setConsent(false);
    }
    if (next) {
      setSignIn(undefined);
      setVerification(undefined);
      setDiagnostic(undefined);
      setSourceId("");
      retryAddresses.current = [];
      setHistoryAccount(undefined);
    }
    setOpen(next);
  };

  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button
          variant="outline"
          className="w-full"
          disabled={loading}
          data-testid="login-link-device"
        >
          <Monitor aria-hidden="true" className="h-4 w-4" />
          {t("deviceEnrollment.trigger")}
        </Button>
      </DialogTrigger>
      {cancelFailed && !open && (
        <p className="mt-2 text-sm text-destructive" role="alert">
          {t("deviceEnrollment.cancelFailed")}
        </p>
      )}
      <DialogContent
        data-testid="device-enrollment-dialog"
        className="max-w-2xl gap-3 [overflow-wrap:anywhere]"
        closeDisabled={publishing}
        onOpenAutoFocus={(event) => {
          const dialog =
            findDevices.current?.closest<HTMLElement>('[role="dialog"]');
          if (!dialog) return;
          event.preventDefault();
          dialog.focus();
        }}
        onCloseAutoFocus={(event) => {
          if (!returnToLogin.current) return;
          const field = document.getElementById(returnToLogin.current);
          returnToLogin.current = null;
          if (field) {
            event.preventDefault();
            field.focus();
          }
        }}
        onEscapeKeyDown={(event) => {
          if (attempt.current?.completing) event.preventDefault();
        }}
        onInteractOutside={(event) => {
          if (attempt.current?.completing) event.preventDefault();
        }}
      >
        {verification ? (
          <>
            <DialogHeader>
              <DialogTitle>{t("totp.title")}</DialogTitle>
              <DialogDescription>
                {!local && (
                  <span className="block">{t("deviceEnrollment.saved")}</span>
                )}{" "}
                {t("totp.required")} {t("deviceEnrollment.verificationLimit")}
              </DialogDescription>
            </DialogHeader>
            <form
              className="space-y-3"
              onSubmit={(event) => {
                event.preventDefault();
                void link();
              }}
            >
              <Label htmlFor="enrollment-proof">{t("totp.code")}</Label>
              <Input
                id="enrollment-proof"
                autoComplete="one-time-code"
                autoCapitalize="none"
                spellCheck={false}
                value={proof}
                disabled={busy}
                maxLength={128}
                aria-invalid={verification === "invalid"}
                aria-describedby={
                  verification === "invalid"
                    ? "enrollment-proof-error"
                    : undefined
                }
                onChange={(event) => {
                  setProof(event.target.value);
                  setVerification("required");
                }}
              />
              {verification === "invalid" && (
                <p
                  id="enrollment-proof-error"
                  role="alert"
                  className="text-sm text-destructive"
                >
                  {t("totp.invalid")}
                </p>
              )}
              {publishing && recovery && (
                <div className="space-y-2 rounded-md bg-muted/60 p-3 text-sm">
                  <p role="status">{t("deviceEnrollment.unknown")}</p>
                  <SignInRecovery />
                </div>
              )}
              <div className="flex flex-wrap justify-end gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  data-testid="enrollment-cancel"
                  disabled={busy}
                  onClick={() => changeOpen(false)}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="submit"
                  disabled={busy || !proof.trim()}
                  aria-busy={busy}
                  data-testid="enrollment-submit"
                >
                  {t(busy ? "common.loading" : "totp.next")}
                </Button>
              </div>
            </form>
          </>
        ) : signIn ? (
          <>
            <DialogHeader>
              <DialogTitle>
                {t(
                  signIn === "local" || signIn === "changed"
                    ? "deviceEnrollment.local"
                    : signIn === "saved"
                      ? "deviceEnrollment.saved"
                      : "deviceEnrollment.conflict",
                )}
              </DialogTitle>
              <DialogDescription>
                {t(
                  signIn === "changed"
                    ? "deviceEnrollment.changed"
                    : signIn === "local"
                      ? "deviceEnrollment.localRecovery"
                      : signIn === "saved"
                        ? "deviceEnrollment.savedHint"
                        : "deviceEnrollment.conflictHint",
                )}
              </DialogDescription>
            </DialogHeader>
            {cancelFailed && (
              <p role="alert" className="text-sm text-destructive">
                {t("deviceEnrollment.factorCancelFailed")}
              </p>
            )}
            <Button ref={back} onClick={() => changeOpen(false)}>
              {t("deviceEnrollment.back")}
            </Button>
          </>
        ) : (
          <>
            <DialogHeader>
              <DialogTitle className="flex items-center gap-2">
                <ShieldCheck
                  className="size-5 text-verified"
                  aria-hidden="true"
                />
                {t("deviceEnrollment.title")}
              </DialogTitle>
              <DialogDescription>
                {t(
                  ambiguous
                    ? "deviceEnrollment.localRecovery"
                    : local
                      ? "deviceEnrollment.localHint"
                      : "deviceEnrollment.description",
                )}
              </DialogDescription>
            </DialogHeader>
            <div className="grid gap-4 sm:grid-cols-2 sm:gap-6">
              <div className="min-w-0 space-y-2">
                {!ambiguous && (
                  <div className="flex items-start gap-2.5 rounded-lg bg-primary/5 p-3 text-sm">
                    <Monitor
                      className="mt-0.5 size-4 shrink-0 text-primary"
                      aria-hidden="true"
                    />
                    <div>
                      {local?.name && (
                        <p role="status" className="mb-1 font-medium break-all">
                          {local.name}
                        </p>
                      )}
                      <p>
                        {t(
                          selected
                            ? "deviceEnrollment.sourceInstructions"
                            : "deviceEnrollment.chooseFirst",
                        )}
                      </p>
                    </div>
                  </div>
                )}
                <div className="space-y-1.5">
                  <div className="flex flex-wrap items-center justify-between gap-x-2">
                    <Label htmlFor="enrollment-source">
                      {t("deviceEnrollment.source")}
                    </Label>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={scan}
                      disabled={busy}
                      ref={findDevices}
                      data-testid="enrollment-scan"
                    >
                      <RefreshCw
                        aria-hidden="true"
                        className={
                          busy && !publishing
                            ? "animate-spin motion-reduce:animate-none"
                            : ""
                        }
                      />
                      {t("deviceEnrollment.findDevices")}
                    </Button>
                  </div>
                  <AppSelect
                    id="enrollment-source"
                    value={sourceId}
                    disabled={busy || !sources.length}
                    className="h-10 w-full rounded-md border border-input bg-background px-3 text-sm [@media(hover:none)]:min-h-11"
                    onChange={(event) => {
                      const next = sources.find(
                        (s) => s.id === event.target.value,
                      );
                      if (
                        !next ||
                        next.local_login ||
                        next.account_id !== historyAccount
                      )
                        setHistoryAccount(undefined);
                      setCode("");
                      setDiagnostic(undefined);
                      setSourceId(event.target.value);
                      setConsent(false);
                      setError(null);
                    }}
                  >
                    <option value="">
                      {t("deviceEnrollment.chooseSource")}
                    </option>
                    {sources.map((source) => (
                      <option key={source.id} value={source.id}>
                        {sources.length === 1 &&
                        source.local_login &&
                        source.nickname
                          ? source.nickname
                          : `${distinctPrefixes.size === sources.length ? shortId(source.device_id) : source.device_id} · ${source.nickname || t("common.unnamed")}`}
                      </option>
                    ))}
                  </AppSelect>
                  {busy && !publishing && (
                    <p className="text-sm text-muted-foreground" role="status">
                      {t("deviceEnrollment.finding")}
                    </p>
                  )}
                  {!busy && !error && !sources.length && (
                    <p role="status" className="text-sm text-muted-foreground">
                      {t("deviceEnrollment.noSources")}
                    </p>
                  )}
                  {!ambiguous && sourceIdentity}
                </div>
                <details className="text-sm">
                  <DisclosureSummary className="cursor-pointer py-1 text-muted-foreground">
                    {ambiguous
                      ? t("memberProfile.deviceId")
                      : t("linkDevice.connectionTips")}{" "}
                    · {t("deviceEnrollment.directAddress")}
                  </DisclosureSummary>
                  {ambiguous && sourceIdentity}
                  <ul className="mt-1 list-disc space-y-1 pl-4 text-xs text-muted-foreground">
                    <li>{t("linkDevice.networkTip")}</li>
                    <li>{t("linkDevice.awakeTip")}</li>
                    <li>{t("linkDevice.firewallTip")}</li>
                  </ul>
                  <form
                    className="mt-2 space-y-2"
                    onSubmit={(event) => {
                      event.preventDefault();
                      scan();
                    }}
                  >
                    <Label htmlFor="enrollment-targets">
                      {t("deviceEnrollment.addressLabel")}
                    </Label>
                    <Input
                      id="enrollment-targets"
                      ref={address}
                      placeholder="192.168.1.20:47474"
                      value={targets}
                      disabled={busy}
                      maxLength={2048}
                      onChange={(event) => setTargets(event.target.value)}
                      autoComplete="off"
                      spellCheck={false}
                      aria-describedby="enrollment-route-hint"
                    />
                    <p
                      id="enrollment-route-hint"
                      className="text-xs leading-relaxed text-muted-foreground"
                    >
                      {t("deviceEnrollment.addressHint")}
                    </p>
                    <Button
                      type="submit"
                      variant="secondary"
                      size="sm"
                      disabled={busy}
                    >
                      {t("deviceEnrollment.findDevices")}
                    </Button>
                  </form>
                </details>
              </div>
              <div className="min-w-0 space-y-3 border-t pt-3 sm:border-l sm:border-t-0 sm:pl-5 sm:pt-0">
                {ambiguous ? (
                  <div
                    className="flex items-start gap-3 rounded-lg bg-muted/60 p-4"
                    role="status"
                  >
                    <Monitor
                      aria-hidden="true"
                      className="mt-0.5 size-5 shrink-0 text-verified"
                    />
                    <div className="min-w-0">
                      <p className="font-medium">
                        {t("deviceEnrollment.local")}
                      </p>
                    </div>
                  </div>
                ) : (
                  <>
                    <PairingCodeInput
                      key={sourceId}
                      id="enrollment-code"
                      value={code}
                      feedback={error ? "enrollment-feedback" : undefined}
                      disabled={!open || busy || !selected}
                      onChange={(next) => {
                        setCode(next);
                        setConsent(false);
                        setError(null);
                      }}
                    />
                    {!local && (
                      <label
                        className="flex items-start gap-2 text-sm"
                        htmlFor="enrollment-history"
                      >
                        <input
                          id="enrollment-history"
                          type="checkbox"
                          checked={includeHistory}
                          disabled={busy || !selected}
                          onChange={(event) =>
                            setHistoryAccount(
                              event.target.checked
                                ? selected?.account_id
                                : undefined,
                            )
                          }
                          className="mt-0.5 h-4 w-4 shrink-0 accent-signal"
                        />
                        <span>
                          {t("deviceEnrollment.includeHistory")}
                          <span className="mt-1 block text-xs text-muted-foreground">
                            {t("deviceEnrollment.historyHint")}
                          </span>
                        </span>
                      </label>
                    )}
                    <label
                      className="flex items-start gap-2 text-sm"
                      htmlFor="enrollment-consent"
                    >
                      <input
                        id="enrollment-consent"
                        type="checkbox"
                        checked={consent}
                        disabled={busy || !selected || !normalizedCode}
                        onChange={(event) => setConsent(event.target.checked)}
                        className="mt-0.5 h-4 w-4 shrink-0 accent-signal"
                      />
                      <span>{t("deviceEnrollment.consent")}</span>
                    </label>
                  </>
                )}
              </div>
            </div>
            {cancelFailed && (
              <p role="alert" className="text-sm text-destructive">
                {t("deviceEnrollment.cancelFailed")}
              </p>
            )}
            {error && (
              <div
                role="alert"
                id="enrollment-feedback"
                className="text-sm text-destructive"
              >
                <p>{error}</p>
                {diagnostic && (
                  <details className="mt-1 text-xs text-muted-foreground">
                    <DisclosureSummary className="cursor-pointer">
                      {t("linkDevice.technicalDetails")}
                    </DisclosureSummary>
                    <p className="mt-1 whitespace-pre-wrap">{diagnostic}</p>
                  </details>
                )}
              </div>
            )}
            {publishing && recovery && (
              <div className="space-y-2 rounded-md bg-muted/60 p-3 text-sm">
                <p role="status">
                  {t(
                    `deviceEnrollment.${recovery === "unanswered" || recovery === "stalled" ? "unknown" : recovery}`,
                  )}
                </p>
                {recovery === "stalled" ? (
                  <SignInRecovery />
                ) : (
                  <Button
                    variant="outline"
                    disabled={recovery === "checking"}
                    onClick={() => void stopTransfer()}
                    className="h-auto whitespace-normal"
                  >
                    {t(
                      recovery === "checking"
                        ? "common.loading"
                        : recovery === "unanswered"
                          ? "deviceEnrollment.recheckStop"
                          : "deviceEnrollment.stopHere",
                    )}
                  </Button>
                )}
              </div>
            )}
            <div className="flex flex-wrap items-center justify-end gap-2 border-t pt-3">
              {!ambiguous && (
                <p
                  className="mr-auto min-w-0 flex-[1_1_14rem] text-xs text-muted-foreground"
                  role={publishing ? "status" : undefined}
                >
                  {t(
                    publishing
                      ? "deviceEnrollment.linking"
                      : "deviceEnrollment.cancelHint",
                  )}
                </p>
              )}
              <Button
                variant="ghost"
                onClick={() => changeOpen(false)}
                disabled={publishing}
                data-testid="enrollment-cancel"
              >
                {t("common.cancel")}
              </Button>
              {ambiguous ? (
                <Button
                  className="h-auto min-h-10 whitespace-normal"
                  data-testid="enrollment-sign-in"
                  onClick={() => changeOpen(false, true)}
                >
                  {t("deviceEnrollment.signInHere")}
                </Button>
              ) : (
                <Button
                  onClick={() => void link()}
                  disabled={busy || !selected || !consent || !normalizedCode}
                  aria-busy={publishing}
                  data-testid="enrollment-submit"
                  className="h-auto min-h-10 whitespace-normal"
                >
                  {publishing && (
                    <Loader2
                      className="animate-spin motion-reduce:animate-none"
                      aria-hidden="true"
                    />
                  )}
                  {t(
                    local ? "deviceEnrollment.resume" : "deviceEnrollment.link",
                  )}
                </Button>
              )}
            </div>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}

function SignInRecovery() {
  const { t } = useTranslation();
  return (
    <details>
      <DisclosureSummary className="cursor-pointer font-medium">
        {t("deviceEnrollment.recoverSignIn")}
      </DisclosureSummary>
      <p className="mt-2">{t("deviceEnrollment.recoverySteps")}</p>
    </details>
  );
}
