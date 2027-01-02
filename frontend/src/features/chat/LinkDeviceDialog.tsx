import { openUrl } from "@tauri-apps/plugin-opener";
import { playActionSound } from "@/lib/ringtones";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { isDeviceSyncInvalidation } from "@/lib/syncInvalidation";
import {
  type ReactNode,
  createContext,
  useCallback,
  useContext,
  useImperativeHandle,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import {
  Monitor,
  Settings2,
  Smartphone,
  KeyRound,
  Loader2,
  Copy,
  Check,
  X,
} from "lucide-react";
import { QRCodeSVG } from "./chatViews";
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
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { auth, chat, diag } from "@/lib/api";
import { accountDocuments } from "@/lib/api/accountDocuments";
import type {
  AccountLoginSyncStatus,
  DeviceDirectory,
  DeviceSyncPolicy,
  DeviceSyncStatus,
  SyncCategory,
} from "@/lib/api/chat";
import { errorKind, errorMessage, isVerificationCanceled } from "@/lib/error";
import { clientCompatibilityIssue } from "@/lib/clientCompatibility";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { shortId } from "@/lib/format";
import { isContactPeer } from "@/lib/contactVisibility";
import { publishAppearanceBeforeLink } from "@/lib/linkedDevices/appearance";
import { publishContactsBeforeLink } from "@/lib/linkedDevices/contacts";
import { publishDraftsBeforeLink, useDrafts } from "@/store/drafts";
import { useCopyFeedback } from "./useCopyFeedback";
import { useSerialPoll } from "./useSerialPoll";
import { deviceTitle } from "./personalDevice";
import { DeviceIdentity } from "./PersonalDeviceRow";
import { useChat } from "@/store/chat";
import { useAuth } from "@/store/auth";
import { CompatibilityNotice } from "./CompatibilityNotice";

const DEVICE_SYNC_REFRESH_MS = 5_000;

function displayTimeLeft(element: HTMLTimeElement | null, ms: number) {
  if (!element || document.hidden) return;
  const seconds = Math.max(0, Math.ceil(ms / 1000));
  element.textContent =
    Math.floor(seconds / 60) + ":" + String(seconds % 60).padStart(2, "0");
}

const SYNC_OPTIONS = [
  { category: "history", label: "historySync" },
  { category: "attachments", label: "attachmentsSync" },
  { category: "profile", label: "profileSync" },
  { category: "appearance", label: "appearanceSync" },
  { category: "contacts", label: "contactsSync" },
] as const satisfies readonly { category: SyncCategory; label: string }[];

function combinedSyncPhase(
  device: DeviceSyncStatus,
): DeviceSyncStatus["phase"] {
  if (device.phase !== "up_to_date" && device.phase !== "waiting_for_files")
    return device.phase;
  if (device.document_requires_upgrade) return "error";
  if (device.document_phase === "disabled") return "disabled";
  if (device.document_error || device.document_phase === "error")
    return "error";
  return device.document_phase && device.document_phase !== "up_to_date"
    ? device.document_phase
    : device.phase;
}

// The directory supplies display hints only. The native gateway owns the
// revocable list and the full device ID remains the only action target.
function PairingDevice({
  id,
  directory,
  grant = false,
  confirming = false,
}: {
  id: string;
  directory?: DeviceDirectory;
  grant?: boolean;
  confirming?: boolean;
}) {
  const { t } = useTranslation();
  const info = directory?.info[id];
  const web = grant || directory?.phones.includes(id) || info?.client === "pwa";
  const title = deviceTitle(
    directory?.names[id],
    info,
    false,
    t(web ? "linkDevice.webDevice" : "personal.linkedDevice"),
  );
  const identity = <DeviceIdentity device={{ id, title, phone: web, info }} />;
  if (grant) {
    return (
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">{identity}</div>
        {!confirming && (
          <div className="ms-11 text-xs text-muted-foreground">
            {t("memberProfile.deviceId")}{" "}
            <bdi className="whitespace-nowrap font-mono">…{id.slice(-6)}</bdi>
          </div>
        )}
      </div>
    );
  }
  return (
    <details className="min-w-0 flex-1 text-sm">
      <DisclosureSummary className="flex cursor-pointer items-center gap-2 py-1 text-foreground before:shrink-0">
        {identity}
        {!directory?.names[id] && (
          <span className="shrink-0 text-xs text-muted-foreground">
            ID <bdi className="font-mono">…{id.slice(-6)}</bdi>
          </span>
        )}
      </DisclosureSummary>
      <div className="mt-1 text-xs text-muted-foreground">
        {t("memberProfile.deviceId")}{" "}
        <code dir="ltr" className="block select-all break-all text-foreground">
          {id}
        </code>
      </div>
    </details>
  );
}

function syncGroups(statuses: DeviceSyncStatus[], directory?: DeviceDirectory) {
  const current: DeviceSyncStatus[] = [],
    waiting: DeviceSyncStatus[] = [],
    web: DeviceSyncStatus[] = [];
  const revoked = new Set(directory?.revoked);
  const grants = new Set(directory?.phones);
  for (const device of statuses) {
    const id = device.device_id;
    if (revoked.has(id)) continue;
    // Only collapse inert rows. Issues and pending transfers must stay visible.
    if (
      combinedSyncPhase(device) !== "offline" ||
      device.error ||
      device.pending_attachments ||
      device.legacy_file_metadata ||
      device.document_requires_upgrade ||
      device.document_error ||
      device.document_phase === "error" ||
      device.document_phase === "disabled"
    ) {
      current.push(device);
    } else if (grants.has(id)) {
      web.push(device);
    } else {
      waiting.push(device);
    }
  }
  return {
    current,
    waiting,
    web,
    count: current.length + waiting.length + web.length,
  };
}

function linkFailureKey(error: unknown) {
  switch (errorKind(error)) {
    case "link-no-direct-route":
      return "linkDevice.noDirectRoute";
    case "link-connection":
    case "relay-unreachable":
      return "linkDevice.connectionFailed";
    case "link-timeout":
      return "linkDevice.responseTimedOut";
    case "link-rejected":
      return "linkDevice.requestClosed";
    case "link-upgrade-required":
      return "linkDevice.credentialsUpgrade";
    case "link-protocol":
      return "linkDevice.invalidResponse";
    case "invalid-input":
      return "linkDevice.invalidCode";
    case "peer-unknown":
      return "linkDevice.deviceUnavailable";
    default:
      return "linkDevice.couldNotLink";
  }
}

const INVITATION_LIFETIME_MS = 120_000;

// Issuance and cancellation both target one native desktop runtime. A
// second launcher must wait for a late reply and its cleanup before issuing.
function usePairingOperations(scope: string) {
  // Both entry points edit the same LAN settings. Scope edits to the live
  // identity and keep a native write fenced across a launcher replacement.
  const epoch = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  const editor = scope + ":" + epoch;
  const [draft, setDraft] = useState<{ editor: string; value: GatewayDraft }>();
  const gatewayWrite = useRef<Promise<unknown> | null>(null);
  const [writingGateway, setWritingGateway] = useState(false);
  const [unverifiedEditor, setUnverifiedEditor] = useState<string>();
  type Issue = {
    scope: string;
    kind: "computer" | "phone" | "rotation" | "adoption";
  };
  const issuance = useRef<Issue | null>(null);
  const [issuing, setIssuing] = useState<Issue | null>(null);
  // The native sync policy belongs to this login, even if the dialog that
  // requested the change has already been replaced by the other launcher.
  const [policyRevision, refreshPolicy] = useState(0);
  const [syncBusy, setSyncBusy] = useState(false);
  const isIssuing = () => issuance.current?.scope === scope;
  function setIssuance(kind: Issue["kind"] | null) {
    // A previous login cannot release the current login's in-flight request.
    if (!kind && !isIssuing()) return;
    issuance.current = kind ? { scope, kind } : null;
    setIssuing(issuance.current);
  }
  const pending = useRef(new Set<Promise<void>>());
  const [waitingForStop, setWaitingForStop] = useState(false);
  // Share the fence across launchers, but never forward an unscoped native
  // cancellation to a different runtime. Do not retain the code for retry.
  const [failedStop, setFailedStop] = useState<{
    editor: string;
    until: number;
  }>();
  const unconfirmedUntil = failedStop?.until ?? 0;
  useEffect(() => {
    if (!unconfirmedUntil) return;
    const timer = window.setTimeout(
      () => setFailedStop(undefined),
      Math.max(0, unconfirmedUntil - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [unconfirmedUntil]);
  const stopping = useCallback(() => pending.current.size > 0, []);
  function trackStop(request: Promise<void>) {
    pending.current.add(request);
    setWaitingForStop(true);
    void request.finally(() => {
      pending.current.delete(request);
      if (!stopping()) setWaitingForStop(false);
    });
  }
  return {
    isIssuing,
    policyRevision,
    refreshPolicy,
    syncBusy,
    setSyncBusy,
    issuingInvitation:
      issuing?.scope === scope &&
      (issuing.kind === "phone" || issuing.kind === "computer"),
    creatingCode: issuing?.scope === scope,
    creatingPhone: issuing?.scope === scope && issuing.kind === "phone",
    changingAccount: issuing?.scope === scope && issuing.kind === "adoption",
    setIssuance,
    stopping,
    trackStop,
    gatewayDraft: draft?.editor === editor ? draft.value : {},
    setGatewayDraft: (value: GatewayDraft) => setDraft({ editor, value }),
    clearGatewayDraft: (saved: GatewayDraft) =>
      setDraft((current) =>
        current?.editor === editor && current.value === saved
          ? undefined
          : current,
      ),
    gatewayWrite,
    writingGateway,
    setWritingGateway,
    gatewayUnverified: unverifiedEditor === editor,
    invalidateGateway: () => setUnverifiedEditor(editor),
    confirmGateway: () =>
      setUnverifiedEditor((current) =>
        current === editor ? undefined : current,
      ),
    recordStop: (until: number) =>
      setFailedStop((previous) =>
        !until
          ? undefined
          : previous && previous.until > until
            ? previous
            : { editor, until },
      ),
    retryStopUntil: failedStop?.editor === editor ? failedStop.until : 0,
    // A retry owns the progress UI while the previous deadline still
    // protects against reissuance if the retry also fails.
    unconfirmed: !waitingForStop && unconfirmedUntil > 0,
    waitingForStop: waitingForStop || unconfirmedUntil > 0,
  };
}
type PairingScope = ReturnType<typeof usePairingOperations> & {
  onLinkResult: (
    success: boolean,
    operation?: "pairing" | "rotation" | "activation",
  ) => void;
  retryAccount?: string;
  activate: (account: string) => Promise<boolean>;
  activating: boolean;
};
const PairingFeedback = createContext<PairingScope | null>(null);

// Account adoption replaces the device list and can close its popover. Keep
// completion feedback with the authenticated session above both launchers.
export function PairingFeedbackProvider({ children }: { children: ReactNode }) {
  const owner = useAuth((state) => state.user?.id);
  const generation = useAuth((state) => state.generation);
  // Only retiring the authenticated login retires a never-resolving native
  // stop. Both launchers and runtime remounts in that login share its fence.
  return (
    <LoginPairingFeedback
      key={`${owner}:${generation}`}
      owner={owner}
      generation={generation}
    >
      {children}
    </LoginPairingFeedback>
  );
}

function LoginPairingFeedback({
  owner,
  generation,
  children,
}: {
  owner: string | undefined;
  generation: number;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const scope = `${owner}:${generation}`;
  const source = useChat((state) => state.myAccountId);
  const operations = usePairingOperations(`${scope}:${source}`);
  // A successful native link has already committed the new account. Reload
  // it in this login even across a runtime remount, never replay the code.
  const [incomplete, setIncomplete] = useState<{
    scope: string;
    source: string;
    account: string;
  }>();
  const [activating, setActivating] = useState("");
  const activeRequest = useRef("");
  const [linkedScope, setLinkedScope] = useState<{
    scope: string;
    success: boolean;
    operation: "pairing" | "rotation" | "activation";
  } | null>(null);
  const current = () => {
    const login = useAuth.getState();
    return (
      !!owner && login.user?.id === owner && login.generation === generation
    );
  };
  const onLinkResult: PairingScope["onLinkResult"] = (
    success,
    operation = "pairing",
  ) => {
    if (!current()) return;
    setLinkedScope({ scope, success, operation });
    playActionSound(success ? "linked" : "retry");
  };
  const activate = async (account: string) => {
    if (!current() || activeRequest.current === scope) return false;
    activeRequest.current = scope;
    setActivating(scope);
    try {
      await auth.adoptLinkedAccount();
      if (!current()) return false;
      setIncomplete(undefined);
      onLinkResult(true);
      return true;
    } catch {
      if (current()) {
        setIncomplete({ scope, source, account });
        onLinkResult(false, "activation");
      }
      return false;
    } finally {
      if (activeRequest.current === scope) {
        activeRequest.current = "";
        setActivating("");
      }
    }
  };
  useEffect(() => {
    if (!linkedScope) return;
    const timer = window.setTimeout(() => setLinkedScope(null), 8000);
    return () => window.clearTimeout(timer);
  }, [linkedScope]);
  return (
    <PairingFeedback.Provider
      value={{
        ...operations,
        onLinkResult,
        activate,
        activating: activating === scope,
        retryAccount:
          incomplete?.scope === scope &&
          (incomplete.source === source ||
            incomplete.account === source ||
            !source)
            ? incomplete.account
            : undefined,
      }}
    >
      {children}
      {linkedScope?.scope === scope &&
        createPortal(
          <div
            role={linkedScope.success ? "status" : "alert"}
            data-testid={
              linkedScope.operation === "rotation"
                ? "rotation-notice"
                : linkedScope.success
                  ? "pairing-success-notice"
                  : "pairing-failure-notice"
            }
            className="pairing-success fixed bottom-6 left-1/2 z-[70] flex w-[calc(100vw-3rem)] max-w-md -translate-x-1/2 items-start gap-3 rounded-lg border bg-popover p-4 text-sm text-foreground shadow-elevation"
          >
            {linkedScope.success && (
              <Check
                aria-hidden="true"
                className="action-success mt-0.5 h-5 w-5 shrink-0 text-verified"
              />
            )}
            <span className="min-w-0 flex-1">
              {t(
                linkedScope.operation === "activation"
                  ? "linkDevice.retryActivation"
                  : linkedScope.operation === "rotation"
                    ? linkedScope.success
                      ? "linkDevice.rotationDone"
                      : "linkDevice.rotationFailed"
                    : linkedScope.success
                      ? "linkDevice.linked"
                      : "linkDevice.couldNotLink",
              )}
            </span>
            <button
              type="button"
              aria-label={t("common.dismiss")}
              onClick={() => setLinkedScope(null)}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <X aria-hidden="true" className="h-4 w-4" />
            </button>
          </div>,
          document.body,
        )}
    </PairingFeedback.Provider>
  );
}

export function LinkDeviceDialog({
  menuItem = false,
  welcome = false,
  phoneGrant,
}: {
  menuItem?: boolean;
  welcome?: boolean;
  phoneGrant?: string;
}) {
  const owner = useAuth((state) => state.user?.id);
  const generation = useAuth((state) => state.generation);
  const runtime = useChat(
    (state) => `${state.myAccountId}:${state.runEpoch}:${state.identityEpoch}`,
  );
  const pairing = useContext(PairingFeedback);
  if (!owner) return null;
  if (!pairing)
    throw new Error("LinkDeviceDialog requires PairingFeedbackProvider");
  return (
    <OwnedLinkDeviceDialog
      key={`${owner}:${generation}:${runtime}`}
      owner={owner}
      menuItem={menuItem}
      welcome={welcome}
      phoneGrant={phoneGrant}
      pairing={pairing}
    />
  );
}

function OwnedLinkDeviceDialog({
  owner,
  menuItem,
  welcome,
  phoneGrant,
  pairing: {
    isIssuing,
    policyRevision,
    refreshPolicy,
    syncBusy,
    setSyncBusy,
    issuingInvitation,
    creatingCode,
    creatingPhone,
    changingAccount,
    setIssuance,
    onLinkResult,
    activate,
    activating,
    retryAccount,
    gatewayDraft,
    setGatewayDraft,
    clearGatewayDraft,
    gatewayWrite,
    writingGateway,
    setWritingGateway,
    gatewayUnverified,
    invalidateGateway,
    confirmGateway,
    stopping,
    trackStop,
    waitingForStop,
    unconfirmed,
    recordStop,
    retryStopUntil,
  },
}: {
  owner: string;
  menuItem: boolean;
  welcome: boolean;
  phoneGrant?: string;
  pairing: PairingScope;
}) {
  const { t } = useTranslation();
  const generation = useRef(useAuth.getState().generation).current;
  const ownsSession = () => {
    const current = useAuth.getState();
    return current.user?.id === owner && current.generation === generation;
  };
  const translate = useRef(t);
  useEffect(() => {
    translate.current = t;
  }, [t]);
  const user = useAuth((state) => state.user);
  const myAccountId = useChat((s) => s.myAccountId);
  const peers = useChat((s) => s.peers);
  const setError = useChat((s) => s.setError);

  const [open, setOpen] = useState(false);
  const [pane, setPane] = useState<"web" | "computer" | "sync">("web");
  const [gateway, setGateway] = useState<GatewaySettings>();
  const gatewayEdited =
    Object.keys(gatewayChanges(gatewayDraft, gateway)).length > 0;
  const [gatewayBusy, setGatewayBusy] = useState(false);
  const [grantsVisible, setGrantsVisible] = useState(false);
  // A native save or revocation outlives a dismissed panel. New inventory
  // reads wait for that write, while earlier read results remain visit-scoped.
  const gatewayVisit = useRef(0);
  const protectGateway = gatewayEdited || writingGateway;
  const [phoneOrigins, setPhoneOrigins] = useState<string[]>([]);
  const [phoneOrigin, setPhoneOrigin] = useState("");
  const refreshGateway = useRef<() => Promise<void>>(null);
  const gatewayPanel = useRef<HTMLDetailsElement>(null);
  const recheckGateway = useRef(false);
  const [phoneTarget, setPhoneTarget] = useState("");
  const [expiredRoot, setExpiredRoot] = useState<string>();
  const [cancellation, setCancellation] = useState<{
    stopping: boolean;
    close: boolean;
  }>();
  const [phoneUrl, setPhoneUrl] = useState<string | null>(null);
  const invitationDeadline = useRef(0);
  const latestHostExpiry = useRef(0);
  const releaseInvitation = useRef<(() => void) | null>(null);
  const timeLeft = useRef<HTMLTimeElement>(null);
  const cancelling = !!cancellation;
  // The host deadline survives dismissal. Reuse the visible countdown
  // without retaining the invitation or starting a new invitation lifetime.
  const retryDeadline = open && unconfirmed && !cancelling ? retryStopUntil : 0;
  // The dialog portal can mount after the deadline effect's first tick.
  const mountTimer = useCallback(
    (element: HTMLTimeElement | null) => {
      timeLeft.current = element;
      displayTimeLeft(
        element,
        (retryDeadline ||
          (cancelling
            ? latestHostExpiry.current
            : invitationDeadline.current)) - Date.now(),
      );
    },
    [cancelling, retryDeadline],
  );
  const returnToPhone = useRef(false);
  const latePhoneFocus = useRef<Element | null>(null);
  const phoneExpiry = useRef<HTMLParagraphElement>(null);
  const computerExpiry = useRef<HTMLParagraphElement>(null);
  const expiryNotice = pane === "web" ? phoneExpiry : computerExpiry;
  const focusExpiry = useRef(false);
  const [failedSite, setFailedSite] = useState("");
  const [qrFailed, setQrFailed] = useState(false);
  const cancelRetry = useRef<HTMLButtonElement>(null);
  const siteAttempt = useRef(0);
  const phoneButton = useRef<HTMLButtonElement>(null);
  const phoneTitle = useRef<HTMLHeadingElement>(null);
  const [invitation, setInvitation] = useState<{
    value: string;
    until: number;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const code = invitation?.value;
  const activeInvitation = useRef<HTMLDivElement>(null);
  const returnToGenerate = useRef(false);
  const generate = useRef<HTMLButtonElement>(null);
  const stopStatus = useRef<HTMLParagraphElement>(null);
  const retryStop = useRef<HTMLButtonElement>(null);
  const retryFocus = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const pending = retryFocus.current;
    if (!pending || (waitingForStop && !unconfirmed)) return;
    retryFocus.current = null;
    // Successful cleanup removes the status. A user who moved elsewhere
    // while the host was responding keeps their new focus.
    if (
      !open ||
      (document.activeElement !== pending &&
        document.activeElement !== document.body)
    )
      return;
    const next = unconfirmed
      ? retryStop.current
      : pane === "web"
        ? phoneButton.current
        : pane === "computer"
          ? generate.current
          : null;
    if (next && !next.disabled) next.focus();
    else document.getElementById("link-view-" + pane)?.focus();
  }, [open, pane, waitingForStop, unconfirmed]);
  useEffect(() => {
    if (
      !code &&
      !busy &&
      pane === "computer" &&
      returnToGenerate.current &&
      generate.current
    ) {
      returnToGenerate.current = false;
      if (generate.current.disabled) computerExpiry.current?.focus();
      else generate.current.focus();
    }
  }, [code, busy, pane]);
  useEffect(() => {
    if (code && !creatingCode)
      activeInvitation.current?.querySelector("button")?.focus();
  }, [code, creatingCode]);
  const [codeExpired, setCodeExpired] = useState(false);
  useEffect(() => {
    if (
      codeExpired &&
      pane === "computer" &&
      !waitingForStop &&
      computerExpiry.current === document.activeElement
    ) {
      generate.current?.focus();
    }
  }, [codeExpired, pane, waitingForStop]);
  const [joinPeer, setJoinPeer] = useState("");
  const [joinCode, setJoinCode] = useState("");
  const [accountChangeConfirmed, setAccountChangeConfirmed] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [msgIsError, setMsgIsError] = useState(false);
  const [rotating, setRotating] = useState(false);
  const [linkError, setLinkError] = useState<unknown>(null);
  const linkFeedback = useRef<HTMLDivElement>(null);
  const [refreshStatus, setRefreshStatus] = useState<
    "idle" | "loading" | "done"
  >("idle");
  const [refreshError, setRefreshError] = useState<string | null>(null);
  const contactPeers = peers.filter(isContactPeer);
  const phoneContacts = contactPeers.filter(
    (p) => p.account_id !== myAccountId && /^[a-f0-9]{32}$/.test(p.user_id),
  );
  const selectedContact = phoneContacts.find((p) => p.user_id === phoneTarget);
  const eligibleTarget = selectedContact?.user_id ?? "";
  if (phoneTarget && !eligibleTarget) setPhoneTarget("");
  const pairingPeers = contactPeers.filter(
    (peer) => peer.directly_reachable !== false,
  );
  const hasUnavailablePeers = pairingPeers.length < contactPeers.length;
  const selectedPeer = pairingPeers.find((peer) => peer.user_id === joinPeer);
  const targetLabel = selectedPeer
    ? `${selectedPeer.name || t("common.unnamed")} (${shortId(selectedPeer.user_id)})`
    : "";
  // Passing true to the host durably enables even categories the owner
  // turned off. Only a new opt-in may expand the saved policy.
  const [syncAll, setSyncAll] = useState(false);
  const consentRevision = useRef(0);
  useEffect(() => {
    consentRevision.current++;
    setAccountChangeConfirmed(false);
    setSyncAll(false);
    setLinkError(null);
    setJoinCode("");
  }, [open, joinPeer, selectedPeer?.user_id, selectedPeer?.account_id]);
  const openRef = useRef(false);
  const dialogSession = useRef(0);
  const { status: copyStatus, copy, reset: resetCopy } = useCopyFeedback();
  const [syncPolicy, setSyncPolicy] = useState<DeviceSyncPolicy | null>(null);
  const needsPolicy = !syncAll && !syncPolicy;
  const [syncError, setSyncError] = useState<string | null>(null);
  const [syncStatus, setSyncStatus] = useState<DeviceSyncStatus[]>([]);
  const [syncStatusError, setSyncStatusError] = useState<string | null>(null);
  const [loginStatus, setLoginStatus] = useState<AccountLoginSyncStatus | null>(
    null,
  );
  const [loginStatusFailed, setLoginStatusFailed] = useState(false);
  // Read once for a visible roster, never per row or per sync status tick.
  // The enclosing dialog is keyed by login, account and runtime. Retire a
  // visit before accepting labels for the next one, even for identical IDs.
  const ids =
    pane === "sync"
      ? [...syncStatus, ...(loginStatus?.devices ?? [])].map((d) => d.device_id)
      : pane === "web" && grantsVisible
        ? gateway?.phones
        : undefined;
  const roster =
    open && ids?.length ? pane + "/" + [...new Set(ids)].sort().join(",") : "";
  const [directory, setDirectory] = useState<DeviceDirectory>();
  useLayoutEffect(() => {
    setDirectory(undefined);
    if (!roster || !myAccountId) return;
    let active = true;
    void chat.getDeviceDirectory(owner, myAccountId).then(
      (result) => {
        if (active) setDirectory(result);
      },
      () => {
        /* Offline or older hosts can still identify a device by ID. */
      },
    );
    return () => {
      active = false;
    };
  }, [owner, myAccountId, roster]);
  const groups = syncGroups(syncStatus, directory);
  const linkCompatibility = clientCompatibilityIssue(linkError);

  useEffect(() => {
    if (linkError !== null)
      linkFeedback.current?.scrollIntoView?.({ block: "nearest" });
  }, [linkError]);

  useLayoutEffect(() => {
    if (!open) return;
    let active = true;
    setSyncPolicy(null);
    setSyncError(null);
    setSyncStatus([]);
    setSyncStatusError(null);
    void chat.getDeviceSyncPolicy(owner).then(
      (policy) => {
        if (active) setSyncPolicy(policy);
      },
      (error) => {
        if (active)
          setSyncError(
            translate.current("linkDevice.syncLoadFailed", {
              error: errorMessage(error),
            }),
          );
      },
    );
    return () => {
      active = false;
    };
  }, [open, owner, policyRevision]);

  useSerialPoll(
    open && pane === "sync",
    DEVICE_SYNC_REFRESH_MS,
    () => chat.getDeviceSyncStatus(owner),
    (statuses) => {
      setSyncStatus(statuses);
      setSyncStatusError(null);
    },
    (error) => {
      setSyncStatus([]);
      setSyncStatusError(errorMessage(error));
    },
    "state",
    (change) => isDeviceSyncInvalidation(change, owner),
    // Availability expiry is time-derived and does not always emit a status wake.
    DEVICE_SYNC_REFRESH_MS,
  );

  useSerialPoll(
    open && pane === "sync",
    5_000,
    () => chat.getAccountLoginSyncStatus(owner),
    (status) => {
      if (!ownsSession() || !status || status.account_id !== myAccountId) {
        setLoginStatus(null);
        setLoginStatusFailed(true);
        return;
      }
      setLoginStatus(status);
      setLoginStatusFailed(false);
    },
    () => {
      setLoginStatus(null);
      setLoginStatusFailed(true);
    },
    "account_profile",
    (change) => change.owner === owner,
    DEVICE_SYNC_REFRESH_MS,
  );

  const setSyncCategory = async (category: SyncCategory, enabled: boolean) => {
    if (!syncPolicy || syncBusy || invitation || phoneUrl || isIssuing())
      return;
    setSyncAll(false);
    const session = dialogSession.current;
    setSyncBusy(true);
    setSyncError(null);
    try {
      const policy = await chat.setDeviceSyncCategory(category, enabled, owner);
      if (openRef.current && session === dialogSession.current)
        setSyncPolicy(policy);
    } catch (error) {
      if (openRef.current && session === dialogSession.current)
        setSyncError(
          t("linkDevice.syncSaveFailed", { error: errorMessage(error) }),
        );
    } finally {
      // A replacement launcher may already have read the pre-write policy.
      // Its lifetime is independent of whether this dialog ever reopens.
      if (
        ownsSession() &&
        (!openRef.current || session !== dialogSession.current)
      ) {
        refreshPolicy((value) => value + 1);
      }
      setSyncBusy(false);
    }
  };

  // Closing during issuance can leave an undisplayed invitation on the host.
  // Both cleanup paths must protect all launchers until revocation or expiry.
  const stopLinking = (
    expires: number,
    onStopped?: () => void,
    onFailure?: (error: unknown) => void,
  ) => {
    if (!ownsSession()) return;
    const pending = chat.stopLinking().then(
      () => {
        if (!ownsSession()) return;
        recordStop(0);
        onStopped?.();
      },
      (error) => {
        if (!ownsSession()) return;
        if (expires > Date.now()) recordStop(expires);
        if (onFailure) onFailure(error);
        else setError(error);
      },
    );
    trackStop(pending);
  };

  // Back and close must not imply revocation until the host acknowledges it.
  // Conceal the code while stopping it and leave its original deadline intact.
  const cancelInvitation = (close: boolean) => {
    if ((!phoneUrl && !code) || stopping() || !ownsSession()) return;
    const expires = latestHostExpiry.current;
    if (Date.now() >= expires) return;
    releaseInvitation.current = null;
    const session = dialogSession.current;
    setCancellation({ stopping: true, close });
    resetCopy();
    const current = () =>
      ownsSession() &&
      openRef.current &&
      session === dialogSession.current &&
      Date.now() < expires;
    stopLinking(
      expires,
      () => {
        if (!current()) return;
        returnToPhone.current = !close && !!phoneUrl;
        returnToGenerate.current = !close && !!code;
        setCancellation(undefined);
        setPhoneUrl(null);
        setInvitation(null);
        if (close) changeOpen(false);
      },
      (error) => {
        if (!current()) return;
        setCancellation({ stopping: false, close });
        setError(error);
      },
    );
  };
  const onOpenChange = (v: boolean) => {
    // Close, Escape and Dismiss leave the same session-owned cleanup running.
    // Only an explicit retry may send another stop after rejection.
    if (!v && cancellation) return changeOpen(false);
    if (!v && (phoneUrl || code)) return cancelInvitation(true);
    changeOpen(v);
  };
  function changeOpen(v: boolean) {
    if (v !== openRef.current) dialogSession.current++;
    if (!v) {
      retryFocus.current = null;
      returnToPhone.current = false;
      latePhoneFocus.current = null;
      returnToGenerate.current = false;
      focusExpiry.current = false;
    }
    openRef.current = v;
    setOpen(v);
    setGrantsVisible(false);
    if (v) {
      recheckGateway.current = false;
      // Keep edits, but never carry availability or grant inventory from a
      // previous visit. Opening the disclosure reads current host settings.
      setGateway(undefined);
      setGatewayBusy(false);
      setPane("web");
      setSyncAll(false);
      setLoginStatus(null);
      setLoginStatusFailed(false);
    }
    if (!v) {
      setCancellation(undefined);
      setQrFailed(false);
      setPhoneUrl(null);
      setExpiredRoot(undefined);
      setInvitation(null);
      setCodeExpired(false);
      setConfirmIdentity(false);
      setMsg(null);
      setMsgIsError(false);
      resetCopy();
      setJoinCode("");
      setLinkError(null);
      setRefreshError(null);
      setRefreshStatus("idle");
    }
  }

  useEffect(
    () => () => {
      openRef.current = false;
      dialogSession.current++;
      releaseInvitation.current?.();
      releaseInvitation.current = null;
    },
    [],
  );

  const visit = dialogSession.current;
  const panelVisit = gatewayVisit.current;
  const ownsPanel = () => panelVisit === gatewayVisit.current && currentVisit();
  const currentVisit = () =>
    ownsSession() && openRef.current && visit === dialogSession.current;
  const rootHash = phoneUrl?.match(/&ca=([a-f0-9]{64})\./)?.[1];
  useEffect(() => {
    if (!phoneUrl && !invitation && !retryDeadline) return;
    // A visible code always expires from request time. Once concealed for
    // cancellation, keep Retry available for the remaining host lifetime.
    const deadline =
      retryDeadline ||
      (cancelling
        ? latestHostExpiry.current
        : (invitation?.until ?? invitationDeadline.current));
    // The deadline owns one timer. Only the visible timer text changes,
    // so a countdown tick cannot redraw the QR or restart its lifetime.
    let timer: number;
    const tick = () => {
      window.clearTimeout(timer);
      const ms = deadline - Date.now();
      if (ms <= 0) {
        // Only the login owner releases the failed stop. This view has no
        // invitation to revoke and must never issue a second native stop.
        if (retryDeadline) return;
        // A slow reply can leave the native code valid after we hide it.
        // An explicit cancellation has already consumed this callback.
        const release = releaseInvitation.current;
        releaseInvitation.current = null;
        release?.();
        if (invitation) {
          focusExpiry.current = !release && stopping();
          returnToGenerate.current =
            !focusExpiry.current &&
            (cancelRetry.current === document.activeElement ||
              !!activeInvitation.current?.contains(document.activeElement));
          setInvitation(null);
          setCancellation(undefined);
          setCodeExpired(true);
          return;
        }
        focusExpiry.current =
          (!release && stopping()) ||
          !!document.activeElement?.closest(
            "select, [data-review-certificate], [data-qr-help]",
          );
        returnToPhone.current = !focusExpiry.current;
        setExpiredRoot(rootHash ?? "");
        setCancellation(undefined);
        setPhoneUrl(null);
        return;
      }
      displayTimeLeft(timeLeft.current, ms);
      timer = window.setTimeout(
        tick,
        document.hidden ? ms : Math.min(ms, ((ms - 1) % 1000) + 1),
      );
    };
    tick();
    document.addEventListener("visibilitychange", tick);
    return () => {
      document.removeEventListener("visibilitychange", tick);
      window.clearTimeout(timer);
    };
  }, [phoneUrl, rootHash, invitation, stopping, cancelling, retryDeadline]);

  useEffect(() => {
    if (
      !creatingCode &&
      !waitingForStop &&
      expiredRoot !== undefined &&
      returnToPhone.current &&
      phoneButton.current &&
      !phoneButton.current.disabled
    ) {
      returnToPhone.current = false;
      const unchanged = latePhoneFocus.current === document.activeElement;
      latePhoneFocus.current = null;
      if (
        pane === "web" &&
        openRef.current &&
        (unchanged || document.activeElement === phoneExpiry.current)
      )
        phoneButton.current.focus();
    }
  }, [creatingCode, expiredRoot, waitingForStop, pane, gatewayBusy]);
  const showCode = async (phone = false) => {
    if (
      (!phone && needsPolicy) ||
      (phone && (gatewayWrite.current || gatewayUnverified)) ||
      stopping() ||
      waitingForStop ||
      isIssuing() ||
      syncBusy ||
      busy ||
      invitation ||
      phoneUrl
    )
      return;
    const session = dialogSession.current;
    const sourceAccount = myAccountId;
    const initialFocus = document.activeElement;
    latePhoneFocus.current = null;
    const { runEpoch, identityEpoch } = useChat.getState();
    // An unscoped native stop must never reach a replacement runtime.
    const ownsSourceAccount = () => {
      const current = useChat.getState();
      return (
        ownsSession() &&
        current.myAccountId === sourceAccount &&
        current.runEpoch === runEpoch &&
        current.identityEpoch === identityEpoch
      );
    };
    setIssuance(phone ? "phone" : "computer");
    setQrFailed(false);
    setCancellation(undefined);
    // Keep the expired code's public fingerprint until a valid replacement
    // is ready. Native verification and QR loading can both be cancelled.
    setCodeExpired(false);
    setMsg(null);
    setMsgIsError(false);
    // The host may create the invitation anytime up to its reply. Bound
    // failed revocation from that reply, but display from the earlier request.
    let cleanupDeadline = 0;
    let displayed = false;
    try {
      // Keep the two-minute invitation lifetime available for scanning.
      if (phone) await QRCodeSVG.warm();
      if (
        !ownsSourceAccount() ||
        !openRef.current ||
        session !== dialogSession.current
      )
        return;
      if (phone) {
        if (!QRCodeSVG.loaded()) throw new Error(t("linkDevice.qrLoadFailed"));
        // A delayed native authorization or IPC response must not extend
        // the host's two-minute invitation lifetime.
        const deadline = Date.now() + INVITATION_LIFETIME_MS;
        const issued = await chat.startPhoneLinking();
        cleanupDeadline = Date.now() + INVITATION_LIFETIME_MS;
        if (
          ownsSourceAccount() &&
          openRef.current &&
          session === dialogSession.current
        ) {
          if (Date.now() >= deadline) {
            // No QR was displayed, so there is no remount to restore focus.
            // Respect a selection the user made while verification was open.
            const now = document.activeElement;
            returnToPhone.current =
              now === initialFocus || now === document.body;
            latePhoneFocus.current = returnToPhone.current ? now : null;
            setExpiredRoot((previous) => previous ?? "");
            return;
          }
          const url = typeof issued === "string" ? issued : issued.url;
          const origins = typeof issued === "string" ? [] : issued.origins;
          // The first configured site need not be the one the host issued.
          // Accept only a canonical origin before replacing that prefix.
          const origin = trustedOrigin(
            url.match(/^https:\/\/[^/]+/)?.[0] ?? "",
          );
          if (
            !origin ||
            !url.startsWith(origin + "/") ||
            !Array.isArray(origins) ||
            (origins.length && !origins.includes(origin))
          )
            throw new Error(t("linkDevice.gatewayInvalid"));
          invitationDeadline.current = deadline;
          setExpiredRoot(undefined);
          // Returning from the QR must not reuse the unmounted gateway's
          // inventory, even if the user never closed the parent dialog.
          gatewayVisit.current++;
          setGateway(undefined);
          setGatewayBusy(false);
          siteAttempt.current++;
          setFailedSite("");
          setPhoneTarget("");
          // The host may return stale entries. Only canonical HTTPS origins
          // may receive the invitation fragment or reach the site selector.
          const sites = origins.filter(
            (site) =>
              typeof site === "string" &&
              site.length > 0 &&
              trustedOrigin(site) === site,
          );
          setPhoneOrigins([...new Set(sites)]);
          setPhoneOrigin(origin);
          setPhoneUrl(url);
          displayed = true;
        }
        return;
      }
      // Native authentication precedes sync expansion. Keep the code concealed
      // until all source snapshots are ready, and revoke it if preparation fails.
      // The host owns one-time use. Bound display from before the request
      // so preparing snapshots cannot extend the two-minute window.
      const until = Date.now() + INVITATION_LIFETIME_MS;
      const nextCode = await chat.startLinking(syncAll).finally(() => {
        // Issuance can persist the policy even if the host reply is lost.
        // Retire pre-write reads before deciding who may display this code.
        if (syncAll && ownsSession()) refreshPolicy((value) => value + 1);
      });
      cleanupDeadline = Date.now() + INVITATION_LIFETIME_MS;
      if (
        !ownsSourceAccount() ||
        !openRef.current ||
        session !== dialogSession.current
      )
        return;
      setInvitation(null);
      resetCopy();
      if (syncAll || syncPolicy?.appearance)
        await publishAppearanceBeforeLink(owner);
      if (
        !ownsSourceAccount() ||
        !openRef.current ||
        session !== dialogSession.current
      )
        return;
      if (syncAll || syncPolicy?.contacts)
        await publishContactsBeforeLink(owner);
      if (
        !ownsSourceAccount() ||
        !openRef.current ||
        session !== dialogSession.current
      )
        return;
      if (syncAll || syncPolicy?.history) {
        if (!sourceAccount) throw new Error(t("linkDevice.couldNotLink"));
        await accountDocuments.publishLegacyControls(owner, sourceAccount);
        if (
          !ownsSourceAccount() ||
          !openRef.current ||
          session !== dialogSession.current
        )
          return;
        const report = await publishDraftsBeforeLink(owner);
        if (
          !ownsSourceAccount() ||
          !openRef.current ||
          session !== dialogSession.current
        )
          return;
        if (report.unmapped)
          setMsg(t("linkDevice.draftsUnmapped", { count: report.unmapped }));
      }
      if (
        ownsSourceAccount() &&
        openRef.current &&
        session === dialogSession.current
      ) {
        if (Date.now() >= until) {
          setCodeExpired(true);
          return;
        }
        invitationDeadline.current = until;
        setInvitation({ value: nextCode, until });
        displayed = true;
      }
    } catch (e) {
      if (
        !isVerificationCanceled(e) &&
        ownsSourceAccount() &&
        openRef.current &&
        session === dialogSession.current
      ) {
        if (
          phone &&
          (errorKind(e) === "invalid-input" || errorKind(e) === "validation") &&
          gatewayPanel.current
        ) {
          // Host readiness cannot turn a rejected issuance into a success.
          setQrFailed(true);
          setGateway(undefined);
          gatewayPanel.current.open = true;
          void refreshGateway.current?.();
          gatewayPanel.current.querySelector("summary")?.focus();
        } else {
          setMsgIsError(true);
          setMsg(errorMessage(e));
        }
      }
    } finally {
      if (displayed) {
        latestHostExpiry.current = cleanupDeadline;
        releaseInvitation.current = () => {
          if (
            ownsSourceAccount() &&
            Date.now() < cleanupDeadline &&
            !stopping()
          )
            stopLinking(cleanupDeadline);
        };
      } else if (cleanupDeadline && ownsSourceAccount())
        stopLinking(cleanupDeadline);
      setIssuance(null);
    }
  };

  const copyCode = async () => {
    if (!code || !invitation || Date.now() >= invitation.until) return;
    await copy(() => copySensitiveText(code, t("settings.confirmCopyPrompt")));
  };

  const doLink = async () => {
    const pairingCode = joinCode.replace(/\s+/g, "");
    const consent = consentRevision.current;
    if (
      !selectedPeer ||
      !pairingCode ||
      !accountChangeConfirmed ||
      activating ||
      retryAccount ||
      protectGateway ||
      isIssuing() ||
      !!invitation ||
      !!phoneUrl ||
      busy ||
      syncBusy
    )
      return;
    const session = dialogSession.current;
    // The native commit survives closing this launcher. Its source account
    // must not acquire new LAN drafts from either entry point meanwhile.
    setIssuance("adoption");
    setBusy(true);
    setMsg(null);
    setMsgIsError(false);
    setLinkError(null);
    try {
      const current = () =>
        ownsSession() && openRef.current && session === dialogSession.current;
      let draftFailed = false;
      try {
        await useDrafts.getState().flush();
      } catch {
        draftFailed = true;
      }
      // Reappearing with the same IDs cannot restore a withdrawn confirmation.
      if (!current() || consent !== consentRevision.current) return;
      if (draftFailed || useDrafts.getState().error) {
        setMsgIsError(true);
        setMsg(t("drafts.saveFailed") + " " + t("contactVisibility.retry"));
        return;
      }
      const peer = useChat
        .getState()
        .peers.find((candidate) => candidate.user_id === selectedPeer.user_id);
      if (
        !peer ||
        !isContactPeer(peer) ||
        peer.directly_reachable === false ||
        peer.account_id !== selectedPeer.account_id
      )
        throw {
          kind: "peer-unknown",
          message: "Selected device changed during account setup",
        };
      // The native commit changes this signed-in account even if its dialog
      // closed meanwhile. Reconcile it, but never dismiss a newer dialog.
      const account = await chat.linkDevice(joinPeer, pairingCode, syncAll);
      if (!ownsSession()) return;
      if (current()) {
        setJoinCode("");
        setAccountChangeConfirmed(false);
        setSyncAll(false);
      }
      if ((await activate(account)) && current()) changeOpen(false);
    } catch (e) {
      if (
        !isVerificationCanceled(e) &&
        consent === consentRevision.current &&
        openRef.current &&
        session === dialogSession.current
      ) {
        if (ownsSession()) playActionSound("retry");
        setLinkError(() => e ?? new Error(errorMessage(e)));
      } else if (ownsSession() && !isVerificationCanceled(e)) {
        // Never put private command errors into session-level notices.
        onLinkResult(false);
      }
    } finally {
      setIssuance(null);
      setBusy(false);
    }
  };

  const refreshDevices = async () => {
    if (refreshStatus === "loading" || busy) return;
    const session = dialogSession.current;
    setRefreshStatus("loading");
    setRefreshError(null);
    try {
      await diag.rescan();
      if (ownsSession() && openRef.current && session === dialogSession.current)
        setRefreshStatus("done");
    } catch (error) {
      if (
        ownsSession() &&
        openRef.current &&
        session === dialogSession.current
      ) {
        setRefreshStatus("idle");
        setRefreshError(errorMessage(error));
      }
    }
  };

  const [confirmIdentity, setConfirmIdentity] = useState(false);
  const rekey = async () => {
    if (
      !confirmIdentity ||
      protectGateway ||
      busy ||
      isIssuing() ||
      !ownsSession()
    )
      return;
    setConfirmIdentity(false);
    setRotating(true);
    const session = dialogSession.current;
    setIssuance("rotation");
    setBusy(true);
    setMsg(null);
    setMsgIsError(false);
    try {
      const id = await chat.rekeyAccount();
      if (!ownsSession()) return;
      if (openRef.current && session === dialogSession.current)
        setMsg(t("linkDevice.rekeyed", { id: shortId(id, 12) }));
      else onLinkResult(true, "rotation");
    } catch (e) {
      if (!ownsSession() || isVerificationCanceled(e)) return;
      if (openRef.current && session === dialogSession.current) {
        setMsgIsError(true);
        setMsg(t("linkDevice.rekeyFailed", { error: errorMessage(e) }));
      } else onLinkResult(false, "rotation");
    } finally {
      setIssuance(null);
      setRotating(false);
      setBusy(false);
    }
  };

  const rootInfo = (hash: string) => (
    <div className="w-full rounded-lg bg-muted p-3 text-left text-xs">
      <p>{t("linkDevice.phoneRoot")} · SHA-256</p>
      <code
        className="mt-1 block select-text text-sm leading-5"
        data-testid="phone-root"
      >
        {hash.toUpperCase().match(/.{8}/g)?.join(" ")}
      </code>
    </div>
  );
  const fingerprint = phoneUrl?.match(
    /&tls=1\.[vu]\.\d+\.\d+\.([a-f0-9]{64})(?:&|$)/,
  )?.[1];
  // The one-time invitation and its expiry belong to the gateway. Changing
  // the installation only changes the page that receives the fragment.
  const selectedUrl =
    phoneUrl && phoneOrigin && phoneOrigins.includes(phoneOrigin)
      ? phoneOrigin + phoneUrl.slice(new URL(phoneUrl).origin.length)
      : phoneUrl;
  // Never pass invitation data to a browser. The host is part of the
  // actual issued URL, and the public installation path is fixed.
  const site = selectedUrl && trustedOrigin(new URL(selectedUrl).origin);
  const installation = site ? site + "/mesh-talk/pwa/" : "";
  // Only the origin from the native invitation belongs to this code. Do
  // not reuse draft settings, the device inventory or a link fragment.
  const issuedGateway = phoneUrl?.match(
    /#link=[0-9a-f]{32}(?:\.[0-9a-f]{64}){3}\.(https:\/\/[^/?#&]+)(?:&|$)/,
  )?.[1];
  const gatewayAddress = phoneUrl
    ? trustedOrigin(issuedGateway ?? "")
    : gateway?.running &&
        !gateway.managed &&
        !needsGatewayRestart(gateway) &&
        /^[a-z0-9][a-z0-9-]{0,62}\.local$/i.test(gateway.host)
      ? `https://${gateway.host}:8877`
      : "";
  const connectionHelp = (
    <details
      data-qr-help=""
      className="text-sm"
      onToggle={(event) => {
        if (
          event.currentTarget.open &&
          !phoneUrl &&
          !gatewayBusy &&
          !gateway &&
          !creatingCode
        )
          void refreshGateway.current?.();
      }}
    >
      <DisclosureSummary className="cursor-pointer py-1">
        {t("linkDevice.pairingHelp")}
      </DisclosureSummary>
      <p className="mb-2 leading-relaxed">{t("linkDevice.qrOnComputer")}</p>
      {gatewayAddress && (
        <code className="block select-text py-1 [overflow-wrap:anywhere]">
          {gatewayAddress}
        </code>
      )}
      <p className="leading-relaxed text-muted-foreground">
        {t("linkDevice.webRecovery")}
      </p>
    </details>
  );
  const countdown = (
    <span className="text-muted-foreground">
      {t(
        cancelling || retryDeadline
          ? "linkDevice.latestExpiry"
          : "linkDevice.timeLeft",
      )}{" "}
      <time
        ref={mountTimer}
        role="timer"
        className="font-semibold tabular-nums text-foreground"
      />
    </span>
  );
  if (open && (retryAccount || activating))
    return (
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent data-testid="link-device-dialog">
          <DialogHeader>
            <DialogTitle>{t("linkDevice.retryActivation")}</DialogTitle>
            <DialogDescription>
              {t(activating ? "common.loading" : "linkDevice.activationFailed")}
            </DialogDescription>
          </DialogHeader>
          {retryAccount && (
            <Button
              data-retry-adoption=""
              disabled={activating}
              onClick={async () => {
                if ((await activate(retryAccount)) && currentVisit())
                  changeOpen(false);
              }}
            >
              {t(activating ? "common.loading" : "contactVisibility.retry")}
            </Button>
          )}
        </DialogContent>
      </Dialog>
    );
  if ((phoneUrl || code) && cancellation)
    return (
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent data-testid="link-device-dialog">
          <DialogHeader>
            <DialogTitle>{t("linkDevice.cancelCode")}</DialogTitle>
            <DialogDescription>
              {t(phoneUrl ? "linkDevice.webTitle" : "linkDevice.computerPane")}
            </DialogDescription>
          </DialogHeader>
          <div className="text-center text-sm">{countdown}</div>
          {cancellation.stopping ? (
            <>
              <p
                role="status"
                className="flex items-center justify-center gap-2 text-sm"
              >
                <Loader2
                  aria-hidden="true"
                  className="size-5 animate-spin motion-reduce:animate-none"
                />
                {t("linkDevice.cancelProgress")}
              </p>
              <p className="text-sm">{t("linkDevice.stopPending")}</p>
            </>
          ) : (
            <>
              <p role="alert">{t("linkDevice.cancelFailed")}</p>
              <Button
                autoFocus
                ref={cancelRetry}
                onClick={() => cancelInvitation(cancellation.close)}
              >
                {t("contactVisibility.retry")}
              </Button>
            </>
          )}
          <Button
            data-dismiss-pending={cancellation.stopping ? "" : undefined}
            variant="outline"
            onClick={() => changeOpen(false)}
          >
            {t("common.dismiss")}
          </Button>
        </DialogContent>
      </Dialog>
    );
  const accountDescription = (
    <DialogDescription className="flex min-w-0 items-baseline gap-1">
      <span className="shrink-0">{t("linkDevice.thisAccount")}</span>
      {user?.username && (
        <span
          dir="auto"
          data-pairing-login=""
          title={user.username}
          className="min-w-0 truncate font-medium"
        >
          {user.username}
        </span>
      )}
      <code className="shrink-0 font-mono text-foreground/80">
        {myAccountId ? shortId(myAccountId, 12) : "—"}
      </code>
    </DialogDescription>
  );
  if (phoneUrl && selectedUrl)
    return (
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent
          data-testid="link-device-dialog"
          className="phone-pairing transition-none"
          onOpenAutoFocus={(event) => {
            // The first action varies with the available sites and contacts.
            if (!phoneTitle.current) return;
            event.preventDefault();
            phoneTitle.current.focus({ preventScroll: true });
          }}
        >
          <DialogHeader>
            <DialogTitle ref={phoneTitle} tabIndex={-1}>
              {t("linkDevice.webTitle")}
            </DialogTitle>
            {accountDescription}
          </DialogHeader>
          <div className="phone-pairing-code flex min-w-0 flex-col items-center gap-3 text-center">
            {phoneOrigins.length > 1 && (
              <AppSelect
                aria-label={t("linkDevice.gatewayOrigin")}
                className="h-10 w-full min-w-0 rounded-md border border-input bg-background px-3 text-sm"
                value={phoneOrigin}
                onChange={(e) => {
                  if (!phoneOrigins.includes(e.target.value)) return;
                  siteAttempt.current++;
                  setFailedSite("");
                  setPhoneOrigin(e.target.value);
                }}
              >
                {phoneOrigins.map((origin) => (
                  <option key={origin} value={origin}>
                    {origin === previewOrigin
                      ? t("linkDevice.gatewayPreview")
                      : new URL(origin).host}
                  </option>
                ))}
              </AppSelect>
            )}
            {phoneContacts.length > 0 && (
              <AppSelect
                aria-label={t("linkDevice.phoneTarget")}
                className="h-10 w-full rounded-md border border-input bg-background px-3 text-sm"
                value={eligibleTarget}
                onChange={(e) => setPhoneTarget(e.target.value)}
              >
                <option value="">{t("linkDevice.phoneTarget")}</option>
                {phoneContacts.map((p) => (
                  <option key={p.user_id} value={p.user_id}>
                    {p.name || t("common.unnamed")} ({shortId(p.user_id)})
                  </option>
                ))}
              </AppSelect>
            )}
            <QRCodeSVG
              data-testid="phone-qr"
              value={
                eligibleTarget
                  ? selectedUrl + "&to=" + eligibleTarget
                  : selectedUrl
              }
              size={rootHash ? 387 : 340}
              minVersion={rootHash ? 26 : 15}
              marginSize={4}
              className="max-w-full h-auto"
            />
          </div>
          <section className="flex min-w-0 flex-col items-center gap-3 text-center [overflow-wrap:anywhere]">
            <div className="min-w-0 text-sm leading-tight">
              {installation && (
                <button
                  type="button"
                  data-open-pwa=""
                  className="block w-full rounded-sm text-start font-medium underline underline-offset-2 [overflow-wrap:anywhere] focus-visible:ring-2 focus-visible:ring-ring"
                  onClick={() => {
                    const attempt = ++siteAttempt.current;
                    setFailedSite("");
                    void openUrl(installation).catch(() => {
                      if (currentVisit() && siteAttempt.current === attempt)
                        setFailedSite(installation);
                    });
                  }}
                >
                  {t("linkDevice.openSite")}{" "}
                  <bdi>{new URL(installation).host}</bdi>
                </button>
              )}
              {installation && failedSite === installation && (
                <p role="alert" className="select-text">
                  {t("about.sourceFailed")} {installation}
                </p>
              )}
              {countdown}
            </div>
            <p data-scan-instructions="" className="text-sm">
              {t("linkDevice.scanPhone")}
            </p>
            {rootHash && rootInfo(rootHash)}
            <Button
              variant="outline"
              data-cancel-phone=""
              onClick={() => cancelInvitation(false)}
            >
              {t("linkDevice.cancelCode")}
            </Button>
            {fingerprint && (
              <details data-review-certificate="" className="text-xs">
                <DisclosureSummary className="cursor-pointer">
                  {t("linkDevice.gatewayFingerprint")} (SHA-256)
                </DisclosureSummary>
                <code className="select-text">
                  {fingerprint.toUpperCase().match(/.{4}/g)?.join(" ")}
                </code>
              </details>
            )}
            {connectionHelp}
            {selectedContact && (
              <p
                data-phone-contact=""
                className="min-w-0 max-w-full text-sm [overflow-wrap:anywhere]"
              >
                <bdi>{selectedContact.name || t("common.unnamed")}</bdi>{" "}
                <code className="text-xs text-muted-foreground">
                  {selectedContact.user_id}
                </code>
              </p>
            )}
          </section>
        </DialogContent>
      </Dialog>
    );
  // A late reply can outlive the display deadline. Until the host's code
  // expires, keep the cleanup outcome visible even in an expiry notice.
  const stopNotice = waitingForStop
    ? t(unconfirmed ? "linkDevice.unconfirmed" : "linkDevice.stopPending")
    : null;
  const triggerLabel = t(
    welcome
      ? "linkDevice.connectPhone"
      : phoneGrant
        ? "linkDevice.gateway"
        : "linkDevice.trigger",
  );
  const setupNeeded =
    gateway &&
    !gateway.managed &&
    !gateway.running &&
    !gateway.enabled &&
    !needsGatewayRestart(gateway);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogTrigger asChild>
        <Button
          variant={welcome ? "outline" : "ghost"}
          size={menuItem || welcome ? "sm" : "icon"}
          className={
            welcome
              ? "h-auto min-h-9 gap-2 whitespace-normal"
              : menuItem
                ? "w-full justify-start gap-2.5 px-2"
                : undefined
          }
          {...QRCodeSVG.intent}
          data-testid={
            welcome
              ? "welcome-link-phone"
              : phoneGrant
                ? "phone-access-link"
                : "sidebar-action-link"
          }
          title={triggerLabel}
        >
          <Smartphone className="h-4 w-4" />
          {(menuItem || welcome) && <span>{triggerLabel}</span>}
        </Button>
      </DialogTrigger>
      <DialogContent
        data-testid="link-device-dialog"
        className="max-w-lg"
        onOpenAutoFocus={(event) => {
          if (focusExpiry.current && expiryNotice.current) {
            event.preventDefault();
            focusExpiry.current = false;
            expiryNotice.current.focus();
          } else if (returnToPhone.current && phoneButton.current) {
            event.preventDefault();
            if (phoneButton.current.disabled) expiryNotice.current?.focus();
            else {
              returnToPhone.current = false;
              phoneButton.current.focus();
            }
          } else if (returnToGenerate.current && generate.current) {
            event.preventDefault();
            returnToGenerate.current = false;
            if (generate.current.disabled) expiryNotice.current?.focus();
            else generate.current.focus();
          } else if (welcome && pane === "web" && !gateway && !gatewayBusy) {
            // The welcome action explicitly requests phone setup. Reuse the
            // panel's visit-scoped read without issuing an invitation.
            void refreshGateway.current?.();
          }
        }}
        onEscapeKeyDown={(event) => {
          // Initial focus can move into the confirmation before its Escape
          // listener takes over from the outer layer.
          if (
            confirmIdentity ||
            document.activeElement?.closest("[data-rekey-dialog]")
          ) {
            event.preventDefault();
            setConfirmIdentity(false);
            return;
          }
          if (
            document.activeElement
              ?.closest('[data-testid="phone-gateway"]')
              ?.querySelector("[data-cancel-revoke]")
          )
            event.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("linkDevice.title")}</DialogTitle>
          {accountDescription}
        </DialogHeader>

        <div
          role="group"
          aria-label={t("linkDevice.title")}
          className="grid grid-cols-3 gap-1 rounded-xl bg-muted p-1"
        >
          {(
            [
              ["web", Smartphone],
              ["computer", Monitor],
              ["sync", Settings2],
            ] as const
          ).map(([id, Icon]) => (
            <button
              type="button"
              key={id}
              id={"link-view-" + id}
              aria-controls={"link-pane-" + id}
              aria-pressed={pane === id}
              disabled={
                !!code || busy || creatingCode || gatewayBusy || rotating
              }
              className="flex min-h-11 flex-col items-center justify-center gap-1 rounded-lg px-1 py-2 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-60 motion-reduce:transition-none"
              onClick={() => {
                if (id === pane) return;
                returnToPhone.current = false;
                latePhoneFocus.current = null;
                returnToGenerate.current = false;
                focusExpiry.current = false;
                if (gatewayPanel.current) gatewayPanel.current.open = false;
                if (pane === "web") {
                  recheckGateway.current = !!gateway;
                  gatewayVisit.current++;
                  setGateway(undefined);
                } else if (id === "web" && recheckGateway.current) {
                  recheckGateway.current = false;
                  void refreshGateway.current?.();
                }
                setMsg(null);
                setAccountChangeConfirmed(false);
                setLinkError(null);
                setSyncStatus([]);
                setSyncStatusError(null);
                setLoginStatus(null);
                setLoginStatusFailed(false);
                setPane(id);
              }}
            >
              <Icon aria-hidden="true" className="h-4 w-4" />
              {t(`linkDevice.${id}Pane`)}
            </button>
          ))}
        </div>
        {pane !== "web" && protectGateway && (
          <div className="space-y-2 rounded-lg bg-muted p-3 text-sm">
            <p role="status">
              {t(
                writingGateway ? "common.loading" : "linkDevice.resolveGateway",
              )}
            </p>
            {!writingGateway && (
              <Button
                variant="outline"
                size="sm"
                data-discard-gateway=""
                onClick={() => setGatewayDraft({})}
              >
                {t("linkDevice.discardGateway")}
              </Button>
            )}
          </div>
        )}
        {retryDeadline > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
            {countdown}
            <Button
              variant="outline"
              data-retry-stop=""
              ref={retryStop}
              onFocus={(event) => {
                retryFocus.current = event.currentTarget;
              }}
              onBlur={(event) => {
                if (
                  retryFocus.current === event.currentTarget &&
                  event.relatedTarget
                )
                  retryFocus.current = null;
              }}
              onClick={(event) => {
                if (
                  !currentVisit() ||
                  stopping() ||
                  Date.now() >= retryStopUntil
                )
                  return;
                if (event.currentTarget === document.activeElement) {
                  retryFocus.current =
                    stopStatus.current ?? expiryNotice.current;
                  retryFocus.current?.focus();
                }
                stopLinking(retryStopUntil);
              }}
            >
              {t("linkDevice.retryCancel")}
            </Button>
          </div>
        )}
        {changingAccount && !busy && (
          <p role="status">{t("linkDevice.linkCommit")}</p>
        )}
        {((waitingForStop && !unconfirmed) || issuingInvitation) && (
          <details className="text-sm" data-stop-recovery="">
            <DisclosureSummary className="cursor-pointer py-1">
              {t("linkDevice.stopRecovery")}
            </DisclosureSummary>
            <p className="mb-2">{t("linkDevice.recoverSession")}</p>
            <Button
              variant="outline"
              onClick={() => {
                // A delayed, unscoped stop could cancel a new code. Only
                // explicit retirement of this login can start another host.
                if (
                  ownsSession() &&
                  (stopping() || (issuingInvitation && isIssuing()))
                )
                  void useAuth.getState().logout();
              }}
            >
              {t("sidebar.signOut")}
            </Button>
          </details>
        )}
        {stopNotice &&
          (expiredRoot === undefined || pane !== "web") &&
          (!codeExpired || pane !== "computer") && (
            <p role="status" ref={stopStatus} tabIndex={-1} className="text-sm">
              {stopNotice}
            </p>
          )}
        <div id="link-pane-web" hidden={pane !== "web"} className="space-y-3">
          <section className="space-y-3 rounded-xl bg-primary/5 px-5 py-5 text-center">
            <h3 className="font-display text-lg font-semibold tracking-tight">
              {t("linkDevice.webTitle")}
            </h3>
            <p className="text-sm leading-relaxed text-muted-foreground">
              {t("linkDevice.webSteps")}
            </p>
            {qrFailed && (
              <p role="alert" className="text-sm font-medium text-destructive">
                {t("linkDevice.qrIssueFailed")}
              </p>
            )}
            {!code && expiredRoot !== undefined && (
              <>
                <p
                  role="status"
                  tabIndex={-1}
                  ref={phoneExpiry}
                  className="text-sm"
                >
                  {stopNotice ?? t("linkDevice.phoneExpired")}
                </p>
                {expiredRoot && rootInfo(expiredRoot)}
              </>
            )}
            {!code && gatewayEdited && (
              <p id="link-gateway-draft" role="status" className="text-sm">
                {t("linkDevice.gatewayDraft")}
              </p>
            )}
            {!code && (
              <Button
                hidden={!!setupNeeded && !gatewayUnverified}
                disabled={
                  busy ||
                  creatingCode ||
                  syncBusy ||
                  gatewayBusy ||
                  writingGateway ||
                  gatewayUnverified ||
                  waitingForStop ||
                  needsGatewayRestart(gateway) ||
                  (!!gateway && !gateway.running)
                }
                aria-busy={creatingPhone}
                aria-describedby={
                  gatewayUnverified
                    ? "link-gateway-unverified"
                    : gatewayEdited
                      ? "link-gateway-draft"
                      : undefined
                }
                ref={phoneButton}
                data-testid="link-phone"
                onClick={() => void showCode(true)}
              >
                {creatingPhone ? (
                  <Loader2
                    aria-hidden="true"
                    className="h-4 w-4 animate-spin motion-reduce:animate-none"
                  />
                ) : (
                  <Smartphone className="h-4 w-4" />
                )}
                {t(
                  creatingPhone ? "linkDevice.creatingQr" : "linkDevice.phone",
                )}
              </Button>
            )}
            {!code &&
              !gatewayUnverified &&
              (setupNeeded || (!welcome && !gateway)) && (
                <Button
                  data-setup-phone=""
                  variant={setupNeeded ? "default" : "ghost"}
                  className="h-auto min-h-9 whitespace-normal"
                  disabled={
                    busy || gatewayBusy || writingGateway || creatingCode
                  }
                  onClick={() => {
                    const panel = gatewayPanel.current;
                    if (!panel) return;
                    panel.open = true;
                    const summary = panel.querySelector("summary");
                    summary?.focus();
                    summary?.scrollIntoView?.({ block: "center" });
                  }}
                >
                  {t("linkDevice.setupPhone")}
                </Button>
              )}
          </section>
          {connectionHelp}
          {!code && (
            <PhoneGateway
              owner={owner}
              panel={gatewayPanel}
              refresh={refreshGateway}
              writing={gatewayWrite}
              setWriting={setWritingGateway}
              phoneGrant={phoneGrant}
              snapshot={gateway}
              onDisclosure={setGrantsVisible}
              directory={directory}
              unverified={gatewayUnverified}
              onMismatch={invalidateGateway}
              setValue={(next) => {
                if (!ownsPanel()) return;
                setGateway(next);
                if (next) confirmGateway();
              }}
              busy={gatewayBusy}
              issuing={creatingCode}
              setBusy={(next) => {
                if (ownsPanel()) setGatewayBusy(next);
              }}
              draft={gatewayDraft}
              setDraft={(next) => {
                if (!isIssuing())
                  setGatewayDraft(gatewayChanges(next, gateway));
              }}
              clearSaved={(saved) => {
                if (ownsPanel()) setExpiredRoot(undefined);
                clearGatewayDraft(saved);
              }}
            />
          )}
        </div>
        <div
          id="link-pane-computer"
          hidden={pane !== "computer"}
          className="space-y-4"
        >
          {codeExpired && (
            <p
              role="status"
              ref={computerExpiry}
              tabIndex={-1}
              className="text-sm"
            >
              {stopNotice ?? t("linkDevice.codeExpired")}
            </p>
          )}
          <label
            className="flex items-start gap-3 text-sm leading-relaxed"
            htmlFor="link-sync-all"
          >
            <input
              id="link-sync-all"
              type="checkbox"
              checked={syncAll}
              disabled={
                busy || creatingCode || syncBusy || !!invitation || !!phoneUrl
              }
              onChange={(event) => setSyncAll(event.target.checked)}
              className="mt-1 h-4 w-4 shrink-0 accent-signal"
            />
            <span>
              <span className="block font-medium">
                {t("linkDevice.syncAll")}
              </span>
              <span className="text-xs text-muted-foreground">
                {t("linkDevice.syncAllHint")}
              </span>
            </span>
          </label>

          {/* Show this device's pairing code on the OTHER device. */}
          <section className="space-y-3 rounded-lg border p-4">
            <p className="font-display text-sm font-semibold tracking-tight">
              {t("linkDevice.addDevice")}
            </p>
            <p className="text-sm leading-relaxed">
              {t("linkDevice.keepAccountHint")}
            </p>
            {user?.username && (
              <div
                data-testid="link-source-identity"
                className="space-y-1 break-words text-sm leading-relaxed [overflow-wrap:anywhere]"
              >
                <p>
                  {t("linkDevice.sourceLoginName", { login: user.username })}
                </p>
                {user.display_name?.trim() && (
                  <p>
                    {t("linkDevice.sourceNickname", {
                      nickname: user.display_name,
                    })}
                  </p>
                )}
              </div>
            )}
            {!code ? (
              <>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("linkDevice.showOnOther")}
                </p>
                {needsPolicy &&
                  (syncError ? (
                    <div className="space-y-2 text-sm">
                      <p role="alert" className="[overflow-wrap:anywhere]">
                        {syncError}
                      </p>
                      <Button
                        variant="outline"
                        size="sm"
                        data-retry-policy=""
                        onClick={() => refreshPolicy((value) => value + 1)}
                      >
                        {t("contactVisibility.retry")}
                      </Button>
                    </div>
                  ) : (
                    <p role="status" className="text-sm">
                      {t("common.loading")}
                    </p>
                  ))}
                <Button
                  variant="secondary"
                  size="sm"
                  ref={generate}
                  data-testid="link-show-code"
                  disabled={
                    needsPolicy ||
                    waitingForStop ||
                    creatingCode ||
                    busy ||
                    syncBusy
                  }
                  aria-busy={creatingCode && !creatingPhone && !changingAccount}
                  onClick={() => void showCode()}
                >
                  {creatingCode && !creatingPhone && !changingAccount && (
                    <Loader2
                      aria-hidden="true"
                      className="h-4 w-4 animate-spin motion-reduce:animate-none"
                    />
                  )}
                  {t("linkDevice.showCode")}
                </Button>
              </>
            ) : (
              <div ref={activeInvitation} className="flex items-center gap-4">
                {/* Display-only QR: this is a desktop app with no scanner, so the QR is just
                  a convenience for transcribing the code via a phone camera / future mobile
                  client. The copyable text remains the primary (desktop) path. */}
                <div className="shrink-0 rounded-lg bg-white p-2">
                  <QRCodeSVG value={code} size={104} />
                </div>
                <div className="min-w-0 flex-1 space-y-2">
                  <button
                    type="button"
                    onClick={() => void copyCode()}
                    title={t("common.copy")}
                    className="group flex w-full items-start gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-left transition-colors hover:bg-muted"
                  >
                    {/* The FULL code must be readable (the user types it on the other device),
                      so it's shown grouped in 4s and WRAPS within the column — never
                      truncated, and never wider than the dialog. */}
                    <span
                      data-testid="pairing-code"
                      className="min-w-0 flex-1 break-words font-mono text-base font-semibold leading-relaxed tracking-wider text-signal"
                    >
                      {code.replace(/(.{4})(?=.)/g, "$1 ")}
                    </span>
                    {copyStatus === "copied" ? (
                      <Check className="action-success mt-0.5 h-4 w-4 shrink-0 text-verified" />
                    ) : (
                      <Copy className="mt-0.5 h-4 w-4 shrink-0 opacity-40 group-hover:opacity-100" />
                    )}
                  </button>
                  {copyStatus && (
                    <p
                      role={copyStatus === "failed" ? "alert" : "status"}
                      className={
                        copyStatus === "failed"
                          ? "text-xs text-destructive"
                          : "text-xs text-verified"
                      }
                    >
                      {t(
                        copyStatus === "failed"
                          ? "common.copyFailed"
                          : "common.copied",
                      )}
                    </p>
                  )}
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    {t("linkDevice.qrHint")} {countdown}
                  </p>
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => cancelInvitation(false)}
                  >
                    {t("linkDevice.cancelCode")}
                  </Button>
                </div>
              </div>
            )}
          </section>

          {/* Enter a code FROM another device here. */}
          <section
            className="space-y-2 rounded-lg border p-4"
            inert={!!invitation || !!phoneUrl}
          >
            <p className="font-display text-sm font-semibold tracking-tight">
              {t("linkDevice.haveCode")}
            </p>
            <p className="text-sm leading-relaxed">
              {t("linkDevice.adoptAccountHint")}
            </p>
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t("linkDevice.directConnectionHint")}
            </p>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <label
                htmlFor="link-device-peer"
                className="block text-xs font-medium text-muted-foreground"
              >
                {t("linkDevice.device")}
              </label>
              <Button
                variant="ghost"
                size="sm"
                data-testid="link-refresh-devices"
                disabled={busy || refreshStatus === "loading"}
                onClick={() => void refreshDevices()}
              >
                {t(
                  refreshStatus === "loading"
                    ? "linkDevice.refreshing"
                    : "linkDevice.refreshDevices",
                )}
              </Button>
            </div>
            <AppSelect
              id="link-device-peer"
              value={selectedPeer?.user_id ?? ""}
              disabled={busy}
              aria-describedby="link-device-route-hint"
              onChange={(e) => {
                if (joinPeer !== e.target.value) {
                  setJoinCode("");
                  setAccountChangeConfirmed(false);
                }
                setJoinPeer(e.target.value);
                setLinkError(null);
              }}
              className="h-10 w-full rounded-md border border-input bg-background px-3 text-sm transition-colors hover:border-ring focus-visible:border-ring focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-background [@media(hover:none)]:min-h-11"
            >
              <option value="">{t("linkDevice.pickDevice")}</option>
              {pairingPeers.map((p) => (
                <option key={p.user_id} value={p.user_id}>
                  {p.name || t("common.unnamed")} ({shortId(p.user_id)})
                </option>
              ))}
            </AppSelect>
            <p
              id="link-device-route-hint"
              className="text-xs leading-relaxed text-muted-foreground"
            >
              {t(
                !selectedPeer && hasUnavailablePeers
                  ? "linkDevice.relayOnlyHint"
                  : "linkDevice.deviceHint",
              )}
            </p>
            {refreshStatus === "done" && (
              <p role="status" className="text-xs text-muted-foreground">
                {t("linkDevice.refreshStarted")}
              </p>
            )}
            {refreshError && (
              <p role="alert" className="break-words text-xs text-destructive">
                {t("linkDevice.refreshFailed", { error: refreshError })}
              </p>
            )}
            {selectedPeer && (
              <div
                data-testid="link-account-change"
                className="space-y-1 break-words rounded-md bg-muted/50 p-3 text-sm leading-relaxed"
              >
                <p className="font-medium">
                  {t("linkDevice.accountChange", { device: targetLabel })}
                </p>
                <p>
                  {t("linkDevice.accountChangeIds", {
                    current: myAccountId || "—",
                    target: selectedPeer.account_id || selectedPeer.user_id,
                  })}
                </p>
                <p className="text-xs text-muted-foreground">
                  <code className="block break-all">
                    {selectedPeer.user_id}
                  </code>
                  {t("linkDevice.localProfileHint")}
                </p>
              </div>
            )}
            <label
              htmlFor="link-device-code"
              className="block text-xs font-medium text-muted-foreground"
            >
              {t("linkDevice.pairingCode")}
            </label>
            <div className="space-y-3">
              <Input
                id="link-device-code"
                placeholder={t("linkDevice.pairingCode")}
                value={joinCode}
                disabled={busy || !selectedPeer}
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                aria-describedby={
                  linkError !== null
                    ? "link-device-feedback"
                    : "link-device-code-hint"
                }
                onChange={(e) => {
                  if (e.target.value.trim()) setCodeExpired(false);
                  setJoinCode(e.target.value);
                  setLinkError(null);
                }}
                className="min-w-0 font-mono tracking-widest"
              />
              {selectedPeer && (
                <label
                  className="flex items-start gap-2 text-sm leading-relaxed"
                  htmlFor="link-account-consent"
                >
                  <input
                    id="link-account-consent"
                    type="checkbox"
                    className="mt-1 h-4 w-4 shrink-0 accent-signal"
                    checked={accountChangeConfirmed}
                    disabled={busy}
                    onChange={(event) =>
                      setAccountChangeConfirmed(event.target.checked)
                    }
                  />
                  <span className="min-w-0 [overflow-wrap:anywhere]">
                    {t("linkDevice.confirmAccountChange", {
                      device: targetLabel,
                    })}
                  </span>
                </label>
              )}
              {(accountChangeConfirmed || (busy && !rotating)) && (
                <p id="link-commit" className="text-sm">
                  {t("linkDevice.linkCommit")}
                </p>
              )}
              <Button
                data-testid="link-adopt-account"
                aria-describedby={
                  accountChangeConfirmed || (busy && !rotating)
                    ? "link-commit"
                    : undefined
                }
                disabled={
                  protectGateway ||
                  !selectedPeer ||
                  !joinCode.trim() ||
                  !accountChangeConfirmed ||
                  creatingCode ||
                  !!invitation ||
                  syncBusy ||
                  busy
                }
                onClick={doLink}
                aria-busy={busy && !rotating}
                className="h-auto min-h-10 w-full whitespace-normal py-2"
              >
                {busy && !rotating && (
                  <span aria-hidden="true" className="connection-pulse" />
                )}
                <span
                  aria-live="polite"
                  className="min-w-0 [overflow-wrap:anywhere]"
                >
                  {t(
                    busy && !rotating
                      ? "linkDevice.connecting"
                      : "linkDevice.adoptAccount",
                    {
                      device: targetLabel || t("linkDevice.selectedDevice"),
                    },
                  )}
                </span>
              </Button>
            </div>
            <p
              id="link-device-code-hint"
              className="text-xs leading-relaxed text-muted-foreground"
            >
              {t("linkDevice.codeHint")}
            </p>
            {linkError !== null && (
              <div
                ref={linkFeedback}
                id="link-device-feedback"
                role="alert"
                className="space-y-2 break-words text-sm"
              >
                <p className="font-medium text-destructive">
                  {t(linkFailureKey(linkError))}
                </p>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("linkDevice.retryHint")}
                </p>
                <details className="text-xs text-muted-foreground">
                  <DisclosureSummary className="cursor-pointer py-1">
                    {t("linkDevice.technicalDetails")}
                  </DisclosureSummary>
                  <p className="mt-1 whitespace-pre-wrap break-words">
                    {errorMessage(linkError)}
                  </p>
                </details>
              </div>
            )}
            {linkCompatibility && (
              <CompatibilityNotice
                message={t("linkDevice.credentialsUpgrade")}
                refreshLabel={t("linkDevice.refreshDevices")}
                onRefresh={() => void refreshDevices()}
                chooseLabel={t("createChannel.checkForUpdate")}
                onChoose={() =>
                  window.dispatchEvent(new Event("mesh-talk:open-about"))
                }
              />
            )}
            <details className="text-xs text-muted-foreground">
              <DisclosureSummary className="cursor-pointer py-1">
                {t("linkDevice.connectionTips")}
              </DisclosureSummary>
              <ul className="mt-2 list-disc space-y-1 pl-4 leading-relaxed">
                <li>{t("linkDevice.networkTip")}</li>
                <li>{t("linkDevice.awakeTip")}</li>
                <li>{t("linkDevice.firewallTip")}</li>
              </ul>
            </details>
          </section>
        </div>
        <div id="link-pane-sync" hidden={pane !== "sync"} className="space-y-4">
          <section
            className="space-y-2 rounded-lg border p-4"
            data-testid="account-login-sync-status"
            aria-live="polite"
          >
            <p className="font-display text-sm font-semibold tracking-tight">
              {t("linkDevice.loginSyncTitle")}
            </p>
            <p className="text-sm leading-relaxed">
              {t(
                loginStatusFailed
                  ? "linkDevice.loginSyncUnavailable"
                  : !loginStatus
                    ? "linkDevice.loginSyncChecking"
                    : loginStatus.available_revision === null
                      ? "linkDevice.loginSyncWaiting"
                      : loginStatus.applied_revision ===
                          loginStatus.available_revision
                        ? "linkDevice.loginSyncApplied"
                        : "linkDevice.loginSyncApplying",
              )}
            </p>
            {loginStatus?.devices
              .filter(
                (device) => !directory?.revoked.includes(device.device_id),
              )
              .map((device) => (
                <div
                  key={device.device_id}
                  className="space-y-1 border-t pt-2 text-xs leading-relaxed"
                >
                  <PairingDevice id={device.device_id} directory={directory} />
                  <p className="ms-11 text-muted-foreground">
                    {t(
                      device.phase === "unsupported"
                        ? "linkDevice.credentialsUpgrade"
                        : device.phase === "permission_denied"
                          ? "linkDevice.loginSyncAccessDenied"
                          : device.phase === "retry_scheduled"
                            ? "linkDevice.loginSyncRetry"
                            : device.phase === "up_to_date"
                              ? "linkDevice.loginSyncReceived"
                              : device.phase === "synchronizing"
                                ? "linkDevice.loginSyncReceiving"
                                : "linkDevice.loginSyncWaiting",
                    )}
                  </p>
                </div>
              ))}
          </section>

          <section className="space-y-3 rounded-lg border p-4">
            <p className="font-display text-sm font-semibold tracking-tight">
              {t("linkDevice.syncTitle")}
            </p>
            {SYNC_OPTIONS.map(({ category, label }) => (
              <div
                key={category}
                className="flex items-center justify-between gap-4"
              >
                <div className="min-w-0">
                  <p className="text-sm font-medium">
                    {t(`linkDevice.${label}`)}
                  </p>
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    {t(`linkDevice.${label}Description`)}
                  </p>
                </div>
                <Switch
                  checked={syncPolicy?.[category] ?? false}
                  disabled={
                    !syncPolicy ||
                    syncBusy ||
                    busy ||
                    creatingCode ||
                    !!invitation ||
                    !!phoneUrl
                  }
                  aria-label={t(`linkDevice.${label}`)}
                  onCheckedChange={(enabled) =>
                    void setSyncCategory(category, enabled)
                  }
                />
              </div>
            ))}
            {syncError && (
              <p role="alert" className="text-xs text-destructive">
                {syncError}
              </p>
            )}
          </section>
          {(groups.count > 0 || syncStatusError) && (
            <section
              className="space-y-2 rounded-lg border p-4"
              data-sync-devices=""
            >
              <h3 className="font-display text-sm font-semibold">
                {t("linkDevice.syncDevices")}
                {!syncStatusError && " · " + groups.count}
              </h3>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t("linkDevice.syncDevicesHint")}
              </p>
              <div className="divide-y" aria-live="polite">
                {groups.current.map((device) => (
                  <div
                    key={device.device_id}
                    data-sync-device={device.device_id}
                    className="space-y-1 py-2 text-xs text-muted-foreground"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2 text-foreground">
                      <PairingDevice
                        id={device.device_id}
                        directory={directory}
                      />
                      <span className="max-w-[45%]">
                        {t(`linkDevice.syncPhase.${combinedSyncPhase(device)}`)}
                      </span>
                    </div>
                    {combinedSyncPhase(device) === "waiting_for_files" && (
                      <p>{t("linkDevice.waitingForFilesHint")}</p>
                    )}
                    {device.document_requires_upgrade ? (
                      <p role="alert">{t("linkDevice.documentsUpgrade")}</p>
                    ) : device.document_phase === "disabled" ? (
                      <p>{t("linkDevice.documentsDisabled")}</p>
                    ) : device.document_error ||
                      device.document_phase === "error" ? (
                      <p role="alert">{t("linkDevice.documentsError")}</p>
                    ) : null}
                    {device.legacy_file_metadata && (
                      <p>{t("linkDevice.legacyFileMetadata")}</p>
                    )}
                    {device.pending_attachments > 0 && (
                      <p>
                        {t("linkDevice.pendingAttachments", {
                          count: device.pending_attachments,
                        })}
                      </p>
                    )}
                    {device.error && (
                      <p role="alert" className="text-destructive">
                        {device.error}
                      </p>
                    )}
                  </div>
                ))}
              </div>
              {(
                [
                  ["waiting", groups.waiting],
                  ["web", groups.web],
                ] as const
              ).map(
                ([kind, devices]) =>
                  devices.length > 0 && (
                    <details
                      key={kind}
                      data-idle-sync={kind === "waiting" ? "" : undefined}
                      data-web-sync={kind === "web" ? "" : undefined}
                      className="border-t text-sm"
                    >
                      <DisclosureSummary className="cursor-pointer py-2 font-medium">
                        {t(
                          kind === "web"
                            ? "linkDevice.webDevices"
                            : "linkDevice.syncPhase.offline",
                        )}{" "}
                        · {devices.length}
                      </DisclosureSummary>
                      {kind === "web" && (
                        <p className="mb-2 text-xs leading-relaxed text-muted-foreground">
                          {t("linkDevice.webSyncHint")}
                        </p>
                      )}
                      <div className="divide-y">
                        {devices.map(({ device_id }) => (
                          <div
                            key={device_id}
                            data-sync-device={device_id}
                            className="py-2"
                          >
                            <PairingDevice
                              id={device_id}
                              directory={directory}
                            />
                          </div>
                        ))}
                      </div>
                    </details>
                  ),
              )}
              {syncStatusError && (
                <p role="alert" className="text-xs text-destructive">
                  {t("linkDevice.syncStatusFailed", { error: syncStatusError })}
                </p>
              )}
            </section>
          )}

          {/* Lost / compromised device — rotate the account identity. */}
          <section className="flex items-center justify-between gap-3 rounded-lg border border-destructive/30 bg-destructive/5 p-4">
            <div className="min-w-0">
              <p className="text-sm font-medium">
                {t("linkDevice.lostDevice")}
              </p>
              <p className="text-xs leading-relaxed text-muted-foreground">
                {t("linkDevice.rotateIdentity")}
              </p>
            </div>
            <Dialog open={confirmIdentity} onOpenChange={setConfirmIdentity}>
              <DialogTrigger asChild>
                <Button
                  variant="destructive"
                  size="sm"
                  data-testid="review-rekey"
                  aria-busy={rotating}
                  aria-live="polite"
                  disabled={protectGateway || busy || creatingCode || !!code}
                  className="shrink-0"
                >
                  <KeyRound className="h-4 w-4" />
                  {t(rotating ? "common.loading" : "linkDevice.rekey")}
                </Button>
              </DialogTrigger>
              <DialogContent
                data-rekey-dialog=""
                onOpenAutoFocus={(event) => {
                  event.preventDefault();
                  document.getElementById("cancel-rekey")?.focus();
                }}
              >
                <DialogHeader>
                  <DialogTitle>{t("linkDevice.rotateIdentity")}</DialogTitle>
                  <DialogDescription>
                    {t("linkDevice.rekeyScope")}
                  </DialogDescription>
                </DialogHeader>
                <div className="flex flex-wrap justify-end gap-2">
                  <Button
                    variant="outline"
                    id="cancel-rekey"
                    onClick={() => setConfirmIdentity(false)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    variant="destructive"
                    data-testid="confirm-rekey"
                    onClick={rekey}
                  >
                    {t("linkDevice.rekey")}
                  </Button>
                </div>
              </DialogContent>
            </Dialog>
          </section>
        </div>
        {msg && (
          <p
            role={msgIsError ? "alert" : "status"}
            className={
              msgIsError
                ? "text-sm font-medium text-destructive"
                : "text-sm font-medium text-signal"
            }
          >
            {!msgIsError && msg === t("linkDevice.linked") && (
              <Check className="h-4 w-4 shrink-0" aria-hidden="true" />
            )}
            {msg}
          </p>
        )}
      </DialogContent>
    </Dialog>
  );
}

const productionOrigin = "https://octopusgarage.github.io";
const previewOrigin =
  "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev";
type GatewayDraft = { host?: string; sites?: string[] };
type GatewaySettings = Awaited<ReturnType<typeof chat.phoneGatewaySettings>>;

// Never retain URL credentials, invitation fragments, queries or their
// escaped forms in a login-scoped editor. Blank the field instead of
// extracting a trusted origin from the rejected input.
function gatewayField(value: string) {
  return /[#?@%=&]/.test(value) ? "" : value;
}

// A collapsed or reopened editor discards the host snapshot. Only real
// edits should survive that boundary and override a newly read value.
function gatewayChanges(
  draft: GatewayDraft,
  saved?: GatewaySettings,
): GatewayDraft {
  if (!saved) return draft;
  const changes: GatewayDraft = {};
  if (draft.host !== undefined && draft.host !== saved.host)
    changes.host = draft.host;
  const sites = (saved.origin || productionOrigin).split(",");
  if (
    draft.sites &&
    (draft.sites.length !== sites.length ||
      draft.sites.some((site, i) => site !== sites[i]))
  )
    changes.sites = draft.sites;
  return changes;
}

// Only accept the origin or the installation URL. Avoid silently granting
// a whole site when an unrelated path, credentials or an invitation was pasted.
function trustedOrigin(value: string) {
  const text = value.trim();
  if (!/^https:\/\/[^/?#@*%,\s\\]+(?:\/mesh-talk\/pwa)?\/?$/i.test(text))
    return "";
  try {
    const { origin } = new URL(text);
    return /[*,]/.test(origin) ? "" : origin;
  } catch {
    return "";
  }
}
function gatewayMatches(
  saved: GatewaySettings,
  [host, sites]: [string, string],
) {
  if (saved.managed) return false;
  // A disabled listener can still suggest a hostname for the next setup.
  if (!host) return !saved.enabled && !saved.origin;
  return (
    saved.enabled &&
    saved.host.trim().toLowerCase() === host &&
    saved.origin.split(",").map(trustedOrigin).join(",") === sites
  );
}

function needsGatewayRestart(snapshot?: GatewaySettings) {
  return (
    snapshot?.restartRequired ??
    (!!snapshot && !snapshot.managed && snapshot.enabled !== snapshot.running)
  );
}

function canRetryGateway(snapshot?: GatewaySettings) {
  if (!snapshot) return true;
  return (
    !needsGatewayRestart(snapshot) &&
    (snapshot.running ? !snapshot.phones : snapshot.enabled || snapshot.managed)
  );
}

function PhoneGateway({
  onMismatch,
  unverified,
  writing,
  setWriting,
  refresh,
  owner,
  panel,
  phoneGrant,
  directory,
  onDisclosure,
  snapshot,
  setValue,
  busy,
  issuing,
  setBusy,
  draft,
  setDraft,
  clearSaved,
}: {
  owner: string;
  writing: React.RefObject<Promise<unknown> | null>;
  setWriting: (value: boolean) => void;
  refresh: React.RefObject<(() => Promise<void>) | null>;
  panel: React.RefObject<HTMLDetailsElement | null>;
  phoneGrant?: string;
  directory?: DeviceDirectory;
  onDisclosure: (visible: boolean) => void;
  snapshot: GatewaySettings | undefined;
  onMismatch: () => void;
  unverified: boolean;
  setValue: (next: GatewaySettings | undefined) => void;
  busy: boolean;
  issuing: boolean;
  setBusy: (next: boolean) => void;
  clearSaved: (saved: GatewayDraft) => void;
  draft: GatewayDraft;
  setDraft: (next: GatewayDraft) => void;
}) {
  const { t } = useTranslation();
  // Reading the panel during native verification is safe. Mutating the
  // gateway could make the pending invitation describe the wrong settings.
  const writeDisabled = busy || issuing;
  const expanded = useRef(false);
  // Issuance can be rejected after the user opens the disclosure. Invalidate
  // that earlier read, including its failure, without overlapping host calls.
  const reread = useRef(false);
  useImperativeHandle(refresh, () => async () => {
    // An imperative open also queues a toggle event for this same visit.
    expanded.current = !!panel.current?.open;
    if (busy) reread.current = true;
    else await update();
  });
  useEffect(() => {
    if (phoneGrant && panel.current) panel.current.open = true;
  }, [phoneGrant, panel]);
  const value = snapshot && { ...snapshot, ...draft };
  const sites =
    draft.sites ?? (snapshot?.origin || productionOrigin).split(",");
  const origins = sites.map(trustedOrigin);
  const uniqueOrigins = new Set(origins);
  const valid =
    origins.every(Boolean) &&
    uniqueOrigins.size === origins.length &&
    origins.join(",").length <= 2048;
  const setSites = (sites: string[]) => setDraft({ ...draft, sites });
  const restart = needsGatewayRestart(snapshot);
  const status =
    snapshot?.managed && !snapshot.running
      ? t("linkDevice.gatewayManagedStopped")
      : restart
        ? t(
            snapshot?.enabled
              ? "linkDevice.gatewayRestart"
              : "linkDevice.gatewayRestartOff",
          )
        : snapshot?.running
          ? t("linkDevice.gatewayReady")
          : snapshot?.enabled || snapshot?.managed
            ? t("linkDevice.gatewayStopped")
            : snapshot
              ? t("linkDevice.gatewaySetup")
              : "";
  const [notice, setNotice] = useState("");
  const [mismatch, setMismatch] = useState(false);
  const [selected, select] = useState("");
  const previousDevice = useRef("");
  useEffect(() => {
    const root = panel.current;
    if (!root?.open || busy) return;
    if (selected)
      root.querySelector<HTMLButtonElement>("[data-cancel-revoke]")?.focus();
    else if (previousDevice.current) {
      const source = Array.from(
        root.querySelectorAll<HTMLButtonElement>("[data-revoke-device]"),
      ).find(
        (button) => button.dataset.revokeDevice === previousDevice.current,
      );
      (source ?? root.querySelector("summary"))?.focus();
    }
    previousDevice.current = selected;
  }, [panel, selected, busy]);
  async function write<T>(operation: () => Promise<T>) {
    if (writing.current) throw new Error(t("common.loading"));
    const pending = operation();
    writing.current = pending;
    setWriting(true);
    try {
      return await pending;
    } finally {
      writing.current = null;
      setWriting(false);
    }
  }
  async function read() {
    const source = panel.current;
    if (writing.current) await writing.current.catch(() => undefined);
    reread.current = false;
    try {
      const result = await chat.phoneGatewaySettings(owner, undefined);
      if (!reread.current || source !== panel.current) return result;
    } catch (error) {
      if (!reread.current || source !== panel.current) throw error;
    }
    // The launcher stays busy until the fresh inventory settles.
    return chat.phoneGatewaySettings(owner, undefined);
  }
  async function revoke(device: string) {
    if (!value || writeDisabled) return;
    setBusy(true);
    setNotice("");
    try {
      await write(() => chat.revokePhoneAccess(owner, device));
      select("");
      setValue(undefined);
      const current = await chat.phoneGatewaySettings(owner);
      setValue(current);
      const result = t(
        current.phones?.includes(device)
          ? "linkDevice.gatewayStillActive"
          : current.phones
            ? "linkDevice.gatewayRemoved"
            : "linkDevice.gatewayUnknown",
      );
      setNotice(t("memberProfile.deviceId") + " " + device + " · " + result);
    } catch (error) {
      if (!isVerificationCanceled(error)) setNotice(errorMessage(error));
    } finally {
      setBusy(false);
    }
  }
  async function update(change?: [string, string]) {
    if (busy || (change && issuing)) return;
    const collapsed = !change && !panel.current?.open ? panel.current : null;
    const revealRetry = () => {
      if (!collapsed || collapsed !== panel.current) return;
      // Consume the disclosure's toggle so a second read cannot race the first.
      expanded.current = true;
      collapsed.open = true;
    };
    if (!change) setValue(undefined);
    select("");
    setBusy(true);
    setNotice("");
    setMismatch(false);
    try {
      const saved = change
        ? await write(() => chat.phoneGatewaySettings(owner, change))
        : await read();
      if (change && !gatewayMatches(saved, change)) {
        // Invalidate both the grant list and readiness immediately. Keep
        // issuance fenced across launchers until a fresh read succeeds.
        onMismatch();
        setValue(undefined);
        setValue(await read());
        setMismatch(true);
        return;
      }
      setValue(saved);
      if (canRetryGateway(saved)) revealRetry();
      if (!change && phoneGrant && saved.phones?.includes(phoneGrant))
        select(phoneGrant);
      if (change) {
        if (change[0]) clearSaved(draft);
        setNotice(t("linkDevice.gatewaySaved"));
        if (needsGatewayRestart(saved)) {
          const summary = panel.current?.querySelector("summary");
          summary?.focus();
          summary?.scrollIntoView?.({ block: "center" });
        }
      }
    } catch (error) {
      if (!change) setValue(undefined);
      if (!isVerificationCanceled(error)) {
        setNotice(errorMessage(error));
        revealRetry();
      }
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      {unverified && (
        <div data-check-gateway="" className="space-y-2 text-sm">
          <p id="link-gateway-unverified" role="alert">
            {t("linkDevice.gatewayMismatch")}
          </p>
          <Button
            variant="outline"
            disabled={busy}
            onClick={() => {
              if (!panel.current) return;
              expanded.current = true;
              panel.current.open = true;
              panel.current.querySelector("summary")?.focus();
              void update();
            }}
          >
            {t("contactVisibility.retry")}
          </Button>
        </div>
      )}
      {status && (
        <p
          data-gateway-status=""
          role="status"
          className={
            restart || !snapshot?.running
              ? "rounded-md bg-muted px-3 py-2 text-sm font-medium"
              : "text-sm text-muted-foreground"
          }
        >
          {status}
        </p>
      )}
      <details
        ref={panel}
        onKeyDown={(event) => {
          if (event.key === "Escape" && selected && !busy) {
            event.preventDefault();
            event.stopPropagation();
            select("");
          }
        }}
        data-testid="phone-gateway"
        className="text-sm"
        onToggle={(event) => {
          onDisclosure(event.currentTarget.open);
          if (expanded.current === event.currentTarget.open) return;
          expanded.current = event.currentTarget.open;
          if (expanded.current && !busy) {
            select("");
            void update();
          }
        }}
      >
        <DisclosureSummary className="cursor-pointer py-1">
          {t("linkDevice.gateway")}
        </DisclosureSummary>
        {value?.managed ? (
          <p>{t("linkDevice.gatewayManaged")}</p>
        ) : (
          value && (
            <div className="grid gap-2 py-2">
              <p>{t("linkDevice.gatewayHelp")}</p>
              <label>
                {t("linkDevice.gatewayHost")}
                <Input
                  value={value.host}
                  disabled={writeDisabled}
                  placeholder="computer.local"
                  autoComplete="off"
                  onChange={(e) =>
                    setDraft({ ...draft, host: gatewayField(e.target.value) })
                  }
                />
              </label>
              <fieldset className="grid min-w-0 gap-2">
                <legend>{t("linkDevice.gatewayOrigin")}</legend>
                {sites.map((site, index) => (
                  <div className="flex min-w-0 gap-2" key={index}>
                    <Input
                      className="min-w-0"
                      aria-label={
                        t("linkDevice.gatewayOrigin") + " " + (index + 1)
                      }
                      value={site}
                      autoComplete="off"
                      disabled={writeDisabled}
                      spellCheck={false}
                      autoCapitalize="none"
                      placeholder="https://chat.example.org"
                      onChange={(e) =>
                        setSites(
                          sites.map((entry, i) =>
                            i === index ? gatewayField(e.target.value) : entry,
                          ),
                        )
                      }
                    />
                    {sites.length > 1 && (
                      <Button
                        type="button"
                        variant="outline"
                        size="icon"
                        data-remove-origin=""
                        disabled={writeDisabled}
                        aria-label={
                          t("common.remove") +
                          " " +
                          t("linkDevice.gatewayOrigin") +
                          " " +
                          (index + 1)
                        }
                        onClick={() =>
                          setSites(sites.filter((_, i) => i !== index))
                        }
                      >
                        <X className="size-4" />
                      </Button>
                    )}
                  </div>
                ))}
                {sites.length < 8 && (
                  <div className="flex flex-wrap gap-2">
                    {!uniqueOrigins.has(previewOrigin) && (
                      <Button
                        data-add-preview=""
                        variant="outline"
                        size="sm"
                        disabled={writeDisabled}
                        onClick={() => setSites([...sites, previewOrigin])}
                      >
                        {t("linkDevice.gatewayPreview")}
                      </Button>
                    )}
                    <Button
                      data-add-origin=""
                      variant="outline"
                      size="sm"
                      disabled={writeDisabled || !valid}
                      onClick={() => setSites([...sites, ""])}
                    >
                      {t("linkDevice.gatewayAdd")}
                    </Button>
                  </div>
                )}
                {!valid && <p role="alert">{t("linkDevice.gatewayInvalid")}</p>}
                {valid &&
                  sites.some((site, i) => site.trim() !== origins[i]) && (
                    <p className="break-all">{origins.join(" · ")}</p>
                  )}
              </fieldset>
              <div className="flex gap-2">
                <Button
                  disabled={writeDisabled || !value.host.trim() || !valid}
                  onClick={() =>
                    void update([
                      value.host.trim().toLowerCase(),
                      origins.join(","),
                    ])
                  }
                >
                  {t("common.save")}
                </Button>
                {value.enabled && (
                  <Button
                    variant="outline"
                    disabled={writeDisabled}
                    onClick={() => void update(["", ""])}
                  >
                    {t("linkDevice.gatewayOff")}
                  </Button>
                )}
              </div>
            </div>
          )
        )}
        {value?.phones && (
          <section className="mt-3 space-y-2 border-t pt-3" data-web-grants="">
            <h3 className="font-display font-semibold">
              {t("linkDevice.webDevices")} · {value.phones.length}
            </h3>
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t(
                value.phones.length
                  ? "linkDevice.grantHint"
                  : "linkDevice.noGrants",
              )}
            </p>
            <div className="divide-y">
              {value.phones.map((device) => (
                <div key={device} className="space-y-2 py-3">
                  <div className="flex items-center gap-2">
                    <PairingDevice
                      id={device}
                      directory={directory}
                      grant
                      confirming={selected === device}
                    />
                    {selected !== device && (
                      <Button
                        disabled={writeDisabled}
                        variant="outline"
                        aria-label={[
                          t("linkDevice.reviewGrant"),
                          directory?.names[device],
                          t("memberProfile.deviceId") + " " + device,
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                        data-revoke-device={device}
                        onClick={() => {
                          setNotice("");
                          select(device);
                        }}
                      >
                        {t("linkDevice.reviewGrant")}
                      </Button>
                    )}
                  </div>
                  {selected === device && (
                    <div className="flex flex-wrap items-center gap-2 rounded-lg border border-destructive/30 p-3">
                      <p className="w-full text-xs text-muted-foreground">
                        {t("memberProfile.deviceId")}{" "}
                        <code
                          dir="ltr"
                          className="block select-all break-all text-foreground"
                        >
                          {device}
                        </code>
                      </p>
                      <p className="w-full text-sm leading-relaxed">
                        {t("linkDevice.revokeScope")}
                      </p>
                      <Button
                        disabled={writeDisabled}
                        variant="destructive"
                        aria-label={[
                          t("linkDevice.gatewayRevoke"),
                          directory?.names[device],
                          t("memberProfile.deviceId") + " " + device,
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                        onClick={() => void revoke(device)}
                      >
                        {t("linkDevice.gatewayRevoke")}
                      </Button>
                      <Button
                        disabled={busy}
                        variant="outline"
                        data-cancel-revoke=""
                        onClick={() => select("")}
                      >
                        {t("common.cancel")}
                      </Button>
                    </div>
                  )}
                </div>
              ))}
            </div>
          </section>
        )}
        {mismatch && <p role="alert">{t("linkDevice.gatewayMismatch")}</p>}
        <p role="status" className="[overflow-wrap:anywhere]">
          {busy
            ? t("common.loading")
            : notice ||
              (value?.running && !value.phones && !restart
                ? t("linkDevice.gatewayUnknown")
                : "")}
        </p>
        {!busy && !unverified && canRetryGateway(snapshot) && (
          <Button variant="outline" onClick={() => void update()}>
            {t("contactVisibility.retry")}
          </Button>
        )}
      </details>
    </>
  );
}
