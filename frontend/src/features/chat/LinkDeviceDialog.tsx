import { PairingRequests, PairingSession } from "./pairingSession";
import { openUrl } from "@tauri-apps/plugin-opener";
import { playActionSound } from "@/lib/ringtones";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import {
  isDeviceSyncInvalidation,
  subscribeDocumentInvalidation,
} from "@/lib/syncInvalidation";
import { startTrackedRead } from "@/lib/readDeadline";
import { subscribeRefreshActivation } from "@/lib/recoveryRefresh";
import { isNativeWindowMinimized } from "@/lib/nativeWindowVisibility";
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
  MonitorSmartphone,
  QrCode,
  LogOut,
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
import { chat } from "@/lib/api";
import { accountDocuments } from "@/lib/api/accountDocuments";
import type {
  AccountLoginSyncStatus,
  DeviceDirectory,
  DeviceSyncPolicy,
  DeviceSyncStatus,
  SyncCategory,
} from "@/lib/api/chat";
import { errorKind, errorMessage, isVerificationCanceled } from "@/lib/error";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { shortId } from "@/lib/format";
import { isContactPeer } from "@/lib/contactVisibility";
import { publishAppearanceBeforeLink } from "@/lib/linkedDevices/appearance";
import { pairingCode } from "@/lib/linkedDevices/pairingCode";
import { publishContactsBeforeLink } from "@/lib/linkedDevices/contacts";
import { publishDraftsBeforeLink, useDrafts } from "@/store/drafts";
import { useCopyFeedback } from "./useCopyFeedback";
import { useSerialPoll } from "./useSerialPoll";
import { deviceTitle, deviceIdHints } from "./personalDevice";
import { DeviceIdentity } from "./PersonalDeviceRow";
import { useChat } from "@/store/chat";
import { useAuth } from "@/store/auth";

const DEVICE_SYNC_REFRESH_MS = 5_000;
// Peer acknowledgements can advance without an account-profile event.
// Keep their existing five-second window on a separate serial reader.
const ACCOUNT_LOGIN_REFRESH_MS = 5_000;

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
  hints,
  directory,
  grant = false,
  confirming = false,
}: {
  id: string;
  hints: Map<string, string>;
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
  const idHint = hints.get(id) ?? id;
  const identity = (
    <DeviceIdentity
      device={{
        id,
        title,
        phone: web,
        info,
        idHint: grant ? undefined : idHint,
      }}
    />
  );
  if (grant) {
    return (
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">{identity}</div>
        {!confirming && (
          <div className="ms-11 text-xs text-muted-foreground">
            {t("memberProfile.deviceId")}{" "}
            <bdi className="break-all font-mono">
              {idHint === id ? id : "…" + idHint}
            </bdi>
          </div>
        )}
      </div>
    );
  }
  return (
    <details className="min-w-0 flex-1 text-sm">
      <DisclosureSummary className="flex cursor-pointer items-center gap-2 py-1 text-foreground before:shrink-0">
        {identity}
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

function syncGroups(
  statuses: DeviceSyncStatus[],
  revoked: ReadonlySet<string>,
  directory?: DeviceDirectory,
) {
  const current: DeviceSyncStatus[] = [],
    waiting: DeviceSyncStatus[] = [],
    web: DeviceSyncStatus[] = [];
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

const INVITATION_LIFETIME_MS = 120_000;

// Issuance and cancellation both target one native desktop runtime. A
// second launcher must wait for a late reply and its cleanup before issuing.
function usePairingOperations(scope: string) {
  // Both entry points edit the same LAN settings. Scope edits to the live
  // identity and keep a native write fenced across a launcher replacement.
  const epoch = useChat((s) => `${s.myId}:${s.runEpoch}:${s.identityEpoch}`);
  const editor = scope + ":" + epoch;
  const [draft, setDraft] = useState<{ editor: string; value: GatewayDraft }>();
  const gatewayWrite = useRef<Promise<unknown> | null>(null);
  const [writingGateway, setWritingGateway] = useState(false);
  const [unverifiedEditor, setUnverifiedEditor] = useState<string>();
  const requests = useContext(PairingRequests);
  if (!requests) throw new Error("Missing pairing session");
  const { waitingForStop } = requests;
  // The native sync policy belongs to this login, even if the dialog that
  // requested the change has already been replaced by the other launcher.
  const [policyRevision, refreshPolicy] = useState(0);
  const [syncBusy, setSyncBusy] = useState(false);
  const { failedStop, setFailedStop, unconfirmedUntil } = requests;
  return {
    ...requests,
    policyRevision,
    refreshPolicy,
    syncBusy,
    setSyncBusy,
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
type PairingNotice =
  | "rotationDone"
  | "rotationFailed"
  | "computerAccepted"
  | "phoneAccepted"
  | "cancelFailed"
  | "reviewDevices"
  | "syncMayHaveChanged";
type PairingScope = ReturnType<typeof usePairingOperations> & {
  showNotice: (message: PairingNotice) => void;
  clearPairingNotice: () => void;
};
const PairingFeedback = createContext<PairingScope | null>(null);

// Issuance and rotation can outlive the launcher that started them.
export function PairingFeedbackProvider({ children }: { children: ReactNode }) {
  const owner = useAuth((state) => state.user?.id);
  const generation = useAuth((state) => state.generation);
  const session = useContext(PairingRequests);
  const content = (
    <LoginPairingFeedback
      key={`${owner}:${generation}`}
      owner={owner}
      generation={generation}
    >
      {children}
    </LoginPairingFeedback>
  );
  // The full app supplies a longer-lived owner across its lock screen.
  // Standalone chat roots use their own login lifetime.
  return session ? (
    content
  ) : (
    <PairingSession key={`${owner}:${generation}`}>{content}</PairingSession>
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
  const [notice, setNotice] = useState<{ message: PairingNotice } | null>(null);
  const warning = (message: PairingNotice) =>
    message === "rotationFailed" ||
    message === "cancelFailed" ||
    message === "reviewDevices" ||
    message === "syncMayHaveChanged";
  const authorized =
    notice?.message === "computerAccepted" ||
    notice?.message === "phoneAccepted";
  const showNotice = (message: PairingNotice) => {
    const login = useAuth.getState();
    if (!owner || login.user?.id !== owner || login.generation !== generation)
      return;
    setNotice({ message });
    if (warning(message)) playActionSound("retry");
    else if (message === "rotationDone") playActionSound("linked");
  };
  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 8000);
    return () => window.clearTimeout(timer);
  }, [notice]);
  return (
    <PairingFeedback.Provider
      value={{
        ...operations,
        showNotice,
        clearPairingNotice: () =>
          setNotice((current) =>
            current?.message.startsWith("rotation") ? current : null,
          ),
      }}
    >
      {children}
      {notice &&
        (notice.message !== "cancelFailed" || operations.unconfirmed) &&
        createPortal(
          <div
            role={warning(notice.message) ? "alert" : "status"}
            data-testid={
              notice.message.startsWith("rotation")
                ? "rotation-notice"
                : "pairing-notice"
            }
            className="pairing-success fixed bottom-6 left-1/2 z-[70] flex w-[calc(100vw-3rem)] max-w-md -translate-x-1/2 items-start gap-3 rounded-lg border bg-popover p-4 text-sm text-foreground shadow-elevation"
          >
            {authorized && (
              <KeyRound
                aria-hidden="true"
                className="mt-0.5 size-5 shrink-0 text-muted-foreground"
              />
            )}
            {notice.message === "rotationDone" && (
              <Check
                aria-hidden="true"
                className="action-success mt-0.5 h-5 w-5 shrink-0 text-verified"
              />
            )}
            <span className="min-w-0 flex-1">
              {t(`linkDevice.${notice.message}`)}
            </span>
            <button
              type="button"
              aria-label={t("common.dismiss")}
              onClick={() => setNotice(null)}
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
    (state) =>
      `${state.myAccountId}:${state.myId}:${state.runEpoch}:${state.identityEpoch}`,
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
    pendingReceipt,
    isIssuing,
    policyRevision,
    refreshPolicy,
    syncBusy,
    setSyncBusy,
    issuingInvitation,
    creatingCode,
    creatingPhone,
    signingOut,
    setIssuance,
    showNotice,
    clearPairingNotice,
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
  const myDeviceId = useChat((s) => s.myId);
  const sourceReady = !!myAccountId.trim() && !!myDeviceId.trim();
  const ownsSource = () => {
    const state = useChat.getState();
    return (
      sourceReady &&
      ownsSession() &&
      state.myAccountId === myAccountId &&
      state.myId === myDeviceId
    );
  };
  const peers = useChat((s) => s.peers);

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
  // Receipt ownership starts before the invoke, including snapshot preparation.
  // An explicit cancellation still needs the outcome if authorization won.
  type Attempt = {
    canceled?: () => void;
    settled?: boolean;
    expired?: boolean;
    retired?: boolean;
  };
  const activeAttempt = useRef<Attempt | null>(null);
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
  const retryIssueFocus = useRef<HTMLButtonElement | null>(null);
  const phoneTitle = useRef<HTMLHeadingElement>(null);
  const [invitation, setInvitation] = useState<{
    value: string;
    until: number;
    unmapped: number;
  } | null>(null);
  const [busy, setBusy] = useState(false);
  const code = invitation?.value;
  const activeInvitation = useRef<HTMLDivElement>(null);
  const returnToGenerate = useRef(false);
  const generate = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (creatingCode || waitingForStop) return;
    const action = retryIssueFocus.current;
    retryIssueFocus.current = null;
    if (
      action &&
      action ===
        (pane === "computer"
          ? generate.current
          : pane === "web"
            ? phoneButton.current
            : null) &&
      open &&
      !action.disabled &&
      (document.activeElement === document.body ||
        document.activeElement === action.closest('[role="dialog"]'))
    )
      action.focus();
  }, [creatingCode, waitingForStop, open, pane]);
  useLayoutEffect(() => {
    if (
      cancellation &&
      !cancellation.stopping &&
      (document.activeElement === document.body ||
        document.activeElement ===
          cancelRetry.current?.closest('[role="dialog"]'))
    )
      cancelRetry.current?.focus();
  }, [cancellation]);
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
  useLayoutEffect(() => {
    if (
      !code &&
      !busy &&
      pane === "computer" &&
      returnToGenerate.current &&
      generate.current
    ) {
      // Focus can move to a different control while stop_linking settles.
      if (
        document.activeElement !== document.body &&
        document.activeElement !==
          generate.current.closest('[role="dialog"]') &&
        document.activeElement !== computerExpiry.current &&
        document.activeElement !== generate.current
      ) {
        returnToGenerate.current = false;
        return;
      }
      if (generate.current.disabled) {
        computerExpiry.current?.focus();
        return;
      }
      returnToGenerate.current = false;
      generate.current.focus();
    }
  }, [code, busy, pane, waitingForStop, creatingCode, syncBusy]);
  useEffect(() => {
    const invitation = activeInvitation.current;
    if (
      code &&
      !creatingCode &&
      (document.activeElement === document.body ||
        document.activeElement === invitation?.closest('[role="dialog"]'))
    )
      invitation?.querySelector("button")?.focus();
  }, [code, creatingCode]);
  const [codeExpired, setCodeExpired] = useState(false);
  const [phoneInvalidated, setPhoneInvalidated] = useState(false);
  const [computerInvalidated, setComputerInvalidated] = useState(false);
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
  const [msg, setMsg] = useState<string | null>(null);
  const [msgIsError, setMsgIsError] = useState(false);
  const signOutTrigger = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    const action = signOutTrigger.current;
    if (!action || busy) return;
    signOutTrigger.current = null;
    if (
      open &&
      msgIsError &&
      msg &&
      action.isConnected &&
      !action.disabled &&
      (document.activeElement === document.body ||
        document.activeElement === action.closest('[role="dialog"]'))
    )
      action.focus();
  }, [open, busy, msg, msgIsError]);
  const [rotating, setRotating] = useState(false);
  const contactPeers = peers.filter(isContactPeer);
  const phoneContacts = contactPeers.filter(
    (p) => p.account_id !== myAccountId && /^[a-f0-9]{32}$/.test(p.user_id),
  );
  const selectedContact = phoneContacts.find((p) => p.user_id === phoneTarget);
  const eligibleTarget = selectedContact?.user_id ?? "";
  if (phoneTarget && !eligibleTarget) setPhoneTarget("");
  // Passing true to the host durably enables even categories the owner
  // turned off. Only a new opt-in may expand the saved policy.
  const [syncAll, setSyncAll] = useState(false);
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
  // Refresh names and revocations on a directory invalidation, never per row or status tick.
  // The enclosing dialog is keyed by login, account and runtime. Retire a
  // visit before accepting labels for the next one, even for identical IDs.
  const ids =
    pane === "sync"
      ? [...syncStatus, ...(loginStatus?.devices ?? [])].map((d) => d.device_id)
      : pane === "web" && grantsVisible
        ? gateway?.phones
        : undefined;
  // Even an empty visible gateway can receive its first grant from another device.
  const webGrants =
    open && pane === "web" && grantsVisible ? gateway?.phones : undefined;
  const roster = webGrants
    ? "web"
    : open && ids?.length
      ? pane + "/" + [...new Set(ids)].sort().join(",")
      : "";
  const [checkingGrants, setCheckingGrants] = useState(false);
  const [directory, setDirectory] = useState<DeviceDirectory>();
  // A failed refresh may discard labels but cannot reinstate a device.
  // Retain only the latest exclusions in this account/runtime instance.
  const [revoked, setRevoked] = useState<ReadonlySet<string>>(() => new Set());
  useLayoutEffect(() => {
    setDirectory(undefined);
    setCheckingGrants(false);
    if (!roster || !myAccountId) return;
    let active = true;
    let reading = false;
    let dirty = false;
    let checkGrants = false;
    const applyGrants = (phones: GatewaySettings["phones"]) => {
      setCheckingGrants(false);
      setGateway((current) =>
        current && current.phones === webGrants
          ? { ...current, phones }
          : current,
      );
    };
    const refresh = () => {
      if (!active) return;
      if (reading || document.hidden || isNativeWindowMinimized()) {
        dirty = true;
        return;
      }
      dirty = false;
      reading = true;
      const check = checkGrants;
      checkGrants = false;
      const read = startTrackedRead(() =>
        Promise.allSettled([
          chat.getDeviceDirectory(owner, myAccountId),
          check ? chat.phoneGatewaySettings(owner) : undefined,
        ]),
      );
      void read.result
        .then(
          ([labels, inventory]) => {
            if (!active || dirty) return;
            const result =
              labels.status === "fulfilled" ? labels.value : undefined;
            if (result) setRevoked(new Set(result.revoked));
            setDirectory(result);
            if (check) {
              const phones =
                inventory.status === "fulfilled"
                  ? inventory.value?.phones
                  : undefined;
              // Do not replace user-edited gateway settings or start a second
              // directory read if the authoritative list is unchanged.
              applyGrants(
                phones &&
                  phones.length === webGrants?.length &&
                  phones.every((id, i) => id === webGrants[i])
                  ? webGrants
                  : phones,
              );
            }
          },
          () => {
            if (!active || dirty) return;
            setDirectory(undefined);
            if (check) applyGrants(undefined);
          },
        )
        .finally(() => {
          void read.settled.then(() => {
            reading = false;
            if (active && dirty) refresh();
          });
        });
    };
    const unsubscribe = subscribeDocumentInvalidation(owner, () => {
      if (webGrants) {
        checkGrants = true;
        setCheckingGrants(true);
      }
      refresh();
    });
    const deactivate = subscribeRefreshActivation(
      () => {
        if (dirty && !reading) refresh();
      },
      { background: false },
    );
    if (!webGrants || webGrants.length) refresh();
    return () => {
      active = false;
      unsubscribe();
      deactivate();
    };
  }, [owner, myAccountId, roster, webGrants]);
  const groups = syncGroups(syncStatus, revoked, directory);
  const hints = deviceIdHints(ids ?? []);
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
    ACCOUNT_LOGIN_REFRESH_MS,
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
    ACCOUNT_LOGIN_REFRESH_MS,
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
    onFailure?: () => void,
    attempt?: Attempt,
  ) => {
    if (!ownsSession()) return;
    const receipt = pendingReceipt.current;
    const pending = chat.stopLinking().then(
      (withdrawn) => {
        if (receipt !== pendingReceipt.current) return;
        if (withdrawn === false && receipt) {
          // The host no longer has the code. A delayed authorization can
          // still arrive after Dismiss, including during a later retry.
          if (expires > Date.now()) recordStop(expires);
          if (ownsSession() && !attempt?.expired) showNotice("reviewDevices");
          return;
        }
        pendingReceipt.current = null;
        recordStop(0);
        // A missing pending code is ambiguous. Only this invitation's
        // receipt can distinguish authorization from early invalidation.
        if (withdrawn !== false && ownsSession()) onStopped?.();
      },
      () => {
        if (attempt?.settled || pendingReceipt.current !== receipt) return;
        // The login outlives an app lock. Carry the deadline but never
        // forward an obsolete failure to the replacement dialog.
        if (expires <= Date.now()) return;
        recordStop(expires);
        if (!ownsSession()) return;
        // Open dialogs own retry feedback. Only a background failure needs
        // a separate notice, scoped to the outstanding invitation.
        if (openRef.current) onFailure?.();
        else showNotice("cancelFailed");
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
    const attempt = activeAttempt.current;
    const finishCancel = () => {
      if (!current() || activeAttempt.current !== attempt) return;
      activeAttempt.current = null;
      returnToPhone.current = !close && !!phoneUrl;
      returnToGenerate.current = !close && !!code;
      setCancellation(undefined);
      setPhoneUrl(null);
      setInvitation(null);
      if (close) changeOpen(false);
    };
    if (attempt) attempt.canceled = finishCancel;
    stopLinking(
      expires,
      finishCancel,
      () => {
        if (!current()) return;
        setCancellation({ stopping: false, close });
      },
      attempt ?? undefined,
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
      activeAttempt.current = null;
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
      clearPairingNotice();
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
      setPhoneInvalidated(false);
      setInvitation(null);
      setCodeExpired(false);
      setConfirmIdentity(false);
      setMsg(null);
      setMsgIsError(false);
      resetCopy();
    }
  }

  useEffect(
    () => () => {
      openRef.current = false;
      dialogSession.current++;
      activeAttempt.current = null;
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
  // Deadline and native invalidation share the same recovery controls.
  const expireInvitation = useCallback(
    (phone: boolean, fingerprint: string | undefined, waiting: boolean) => {
      if (!phone) {
        focusExpiry.current = waiting;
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
        waiting ||
        !!document.activeElement?.closest(
          "select, [data-review-certificate], [data-qr-help]",
        );
      returnToPhone.current = !focusExpiry.current;
      setExpiredRoot(fingerprint ?? "");
      setCancellation(undefined);
      setPhoneUrl(null);
    },
    [],
  );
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
        // Expiry hides the secret immediately. Authorization can already
        // have won the host lock with its receipt still in transit.
        if (activeAttempt.current) activeAttempt.current.expired = true;
        const release = releaseInvitation.current;
        releaseInvitation.current = null;
        release?.();
        expireInvitation(!invitation, rootHash, !release && stopping());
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
  }, [
    phoneUrl,
    rootHash,
    invitation,
    stopping,
    cancelling,
    retryDeadline,
    expireInvitation,
  ]);

  useEffect(() => {
    if (
      !creatingCode &&
      !waitingForStop &&
      !phoneUrl &&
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
  }, [creatingCode, phoneUrl, expiredRoot, waitingForStop, pane, gatewayBusy]);
  const showCode = async (phone = false) => {
    if (
      !ownsSource() ||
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
    const sourceAccount = myAccountId;
    const initialFocus = document.activeElement;
    latePhoneFocus.current = null;
    const { runEpoch, identityEpoch } = useChat.getState();
    // An unscoped native stop must never reach a replacement runtime.
    const ownsSourceAccount = () => {
      const current = useChat.getState();
      return (
        ownsSource() &&
        current.runEpoch === runEpoch &&
        current.identityEpoch === identityEpoch
      );
    };
    clearPairingNotice();
    setIssuance(phone ? "phone" : "computer");
    setQrFailed(false);
    setCancellation(undefined);
    if (!phone) {
      setComputerInvalidated(false);
      // Keep the expired code's public fingerprint until a valid replacement
      // is ready. Native verification and QR loading can both be cancelled.
      setCodeExpired(false);
    }
    setMsg(null);
    setMsgIsError(false);
    // The host may create the invitation anytime up to its reply. Bound
    // failed revocation from that reply, but display from the earlier request.
    let cleanupDeadline = 0;
    let displayed = false;
    const receipt = Symbol();
    pendingReceipt.current = receipt;
    const attempt: Attempt = {};
    let prepared = false;
    activeAttempt.current = attempt;
    let fingerprint: string | undefined;
    const canDisplay = () =>
      activeAttempt.current === attempt &&
      ownsSourceAccount() &&
      currentVisit();
    const retire = () => {
      attempt.retired = true;
      const forget = () => {
        if (activeAttempt.current === attempt) activeAttempt.current = null;
      };
      if (!attempt.expired) forget();
      if (stopping()) return;
      const live = Date.now() < cleanupDeadline;
      if (ownsSourceAccount()) {
        if (!displayed || live)
          stopLinking(cleanupDeadline, forget, undefined, attempt);
      } else if (live) recordStop(cleanupDeadline);
    };
    // A receipt may beat the invoke reply. Update only the issuing
    // visit and never revoke a newer code, even if this IPC arrives late.
    const onInvitationEnd = (authorized: boolean) => {
      if (pendingReceipt.current !== receipt || attempt.settled) return;
      const visible = canDisplay();
      if (
        !visible &&
        (!displayed ||
          !(attempt.canceled || attempt.expired || attempt.retired) ||
          !ownsSourceAccount())
      )
        return;
      pendingReceipt.current = null;
      attempt.settled = true;
      recordStop(0);
      if (!visible) {
        // The initiating view has gone. Only publish the outcome. A new
        // visit, even in the same launcher, keeps its content and focus.
        if (authorized === true)
          showNotice(phone ? "phoneAccepted" : "computerAccepted");
        else clearPairingNotice();
        return;
      }
      if (authorized !== true) clearPairingNotice();
      if (authorized !== true && attempt.expired) {
        activeAttempt.current = null;
        return;
      }
      if (authorized !== true && attempt.canceled) {
        attempt.canceled();
        return;
      }
      activeAttempt.current = null;
      releaseInvitation.current = null;
      if (authorized !== true) {
        if (phone) setPhoneInvalidated(true);
        else setComputerInvalidated(true);
        resetCopy();
        expireInvitation(phone, fingerprint, false);
        return;
      }
      changeOpen(false);
      showNotice(phone ? "phoneAccepted" : "computerAccepted");
    };
    try {
      // Keep the two-minute invitation lifetime available for scanning.
      if (phone) await QRCodeSVG.warm();
      if (!canDisplay()) return;
      if (phone) {
        if (!QRCodeSVG.loaded()) throw new Error(t("linkDevice.qrLoadFailed"));
        // A delayed native authorization or IPC response must not extend
        // the host's two-minute invitation lifetime.
        const deadline = Date.now() + INVITATION_LIFETIME_MS;
        const issued = await chat.startPhoneLinking(onInvitationEnd);
        cleanupDeadline = Date.now() + INVITATION_LIFETIME_MS;
        if (canDisplay()) {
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
            (origins.length && !origins.includes(origin)) ||
            !issuedPhoneGateway(url)
          )
            throw new Error(t("linkDevice.qrDisplayFailed"));
          invitationDeadline.current = deadline;
          setExpiredRoot(undefined);
          setPhoneInvalidated(false);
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
          fingerprint = url.match(/&ca=([a-f0-9]{64})\./)?.[1];
          setPhoneUrl(url);
          displayed = true;
        }
        return;
      }
      // The host requests these writes only after identity verification.
      // It waits without holding the runtime lock and issues no valid code
      // until all selected snapshots are ready for this same visit.
      const until = Date.now() + INVITATION_LIFETIME_MS;
      let unmapped = 0;
      const requireVisit = () => {
        if (!canDisplay()) throw { kind: "authentication-canceled" };
      };
      const prepare = async () => {
        requireVisit();
        if (syncAll || syncPolicy?.appearance) {
          await publishAppearanceBeforeLink(owner);
          requireVisit();
        }
        if (syncAll || syncPolicy?.contacts) {
          await publishContactsBeforeLink(owner);
          requireVisit();
        }
        if (syncAll || syncPolicy?.history) {
          if (!sourceAccount) throw new Error(t("linkDevice.couldNotLink"));
          await accountDocuments.publishLegacyControls(owner, sourceAccount);
          requireVisit();
          const report = await publishDraftsBeforeLink(owner);
          requireVisit();
          unmapped = report.unmapped;
        }
        prepared = true;
      };
      // A single opt-in may update the saved policy. Never replay the choice.
      setSyncAll(false);
      const nextCode = await chat
        .startLinking(syncAll, onInvitationEnd, prepare)
        .finally(() => {
          if (syncAll && ownsSession()) refreshPolicy((value) => value + 1);
        });
      cleanupDeadline = Date.now() + INVITATION_LIFETIME_MS;
      if (!canDisplay()) return;
      setInvitation(null);
      resetCopy();
      // Older native commands lack the preparation handshake. Keep their
      // code concealed and retire it on any snapshot failure.
      if (!prepared) await prepare();
      if (canDisplay()) {
        if (Date.now() >= until) {
          // The button never unmounted. Restore lost focus after cleanup
          // only if the keyboard user started here and hasn't moved on.
          if (initialFocus === generate.current)
            retryIssueFocus.current = generate.current;
          setCodeExpired(true);
          return;
        }
        invitationDeadline.current = until;
        setInvitation({ value: nextCode, until, unmapped });
        displayed = true;
      }
    } catch (e) {
      const action = phone ? phoneButton.current : generate.current;
      if (action && initialFocus === action && canDisplay())
        retryIssueFocus.current = action;
      const checkSync = !phone && syncAll && prepared;
      if (checkSync && !canDisplay() && ownsSourceAccount())
        showNotice("syncMayHaveChanged");
      if ((checkSync || !isVerificationCanceled(e)) && canDisplay()) {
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
          if (
            document.activeElement === action ||
            document.activeElement === document.body ||
            document.activeElement ===
              gatewayPanel.current.closest('[role="dialog"]')
          )
            gatewayPanel.current.querySelector("summary")?.focus();
        } else {
          setMsgIsError(true);
          setMsg(
            checkSync ? t("linkDevice.syncMayHaveChanged") : errorMessage(e),
          );
        }
      }
    } finally {
      if (displayed && canDisplay()) {
        latestHostExpiry.current = cleanupDeadline;
        releaseInvitation.current = retire;
      } else if (!attempt.settled) {
        if (activeAttempt.current === attempt) activeAttempt.current = null;
        if (cleanupDeadline) retire();
        else if (pendingReceipt.current === receipt)
          pendingReceipt.current = null;
      }
      setIssuance(null);
    }
  };

  const copyCode = async () => {
    const attempt = activeAttempt.current;
    if (!code || !invitation || !attempt) return;
    const canCopy = () =>
      currentVisit() &&
      ownsSource() &&
      activeAttempt.current === attempt &&
      !attempt.settled &&
      !attempt.canceled &&
      !attempt.expired &&
      Date.now() < invitation.until;
    if (!canCopy()) return;
    await copy(() =>
      copySensitiveText(
        code,
        t("settings.confirmCopyPrompt"),
        undefined,
        canCopy,
      ),
    );
  };

  // The joining computer must have no authenticated session. Carry only
  // navigation intent through logout, never a source, code or consent.
  const leaving = useRef(false);
  const signOut = async (
    purpose: "pair" | "recover",
    trigger: HTMLButtonElement,
  ) => {
    const pairing = purpose === "pair";
    const stalled = () => stopping() || (issuingInvitation && isIssuing());
    if (
      !currentVisit() ||
      protectGateway ||
      gatewayWrite.current ||
      leaving.current ||
      (pairing ? waitingForStop || stopping() || isIssuing() : !stalled()) ||
      busy ||
      syncBusy ||
      code ||
      phoneUrl
    )
      return;
    leaving.current = true;
    signOutTrigger.current = trigger;
    // Recovery must not overwrite the invitation that is still in flight.
    if (pairing) setIssuance("signout");
    setBusy(true);
    setMsg(null);
    try {
      const write = useDrafts.getState().flush();
      const saved = await write.then(
        () => true,
        () => false,
      );
      if (!currentVisit() || gatewayWrite.current || (!pairing && !stalled()))
        return;
      const { error, pending, recovery, isFlushCurrent } = useDrafts.getState();
      if (!saved || error) {
        const reason =
          error === "conflict"
            ? "drafts.conflict"
            : error === "load"
              ? "drafts.loadFailed"
              : "drafts.saveFailed";
        setMsgIsError(true);
        setMsg(t(reason) + " " + t("linkDevice.resolveDrafts"));
        return;
      }
      if (!isFlushCurrent(write)) {
        setMsgIsError(true);
        setMsg(t("linkDevice.draftsChanged"));
        return;
      }
      // A successful draft flush cannot persist rejected text, file handles
      // or an in-flight send. Keep these with the current composer.
      if (
        Object.values(pending).some(Boolean) ||
        [...recovery.values()].some(
          (row) =>
            row.files.length ||
            row.rejected.length ||
            row.transfer ||
            row.sendFailed,
        )
      ) {
        setMsgIsError(true);
        setMsg(t("linkDevice.pendingMessages"));
        return;
      }
      // Hidden React Activity panels retain edits but disconnect effects.
      // Read their current UI flags once at handoff, without copying content
      // or treating a draft acknowledged by the native store as unsaved.
      const workspace = document.querySelector<HTMLElement>(
        "[data-active-workspace][data-unsaved-workspace], [data-active-workspace] [data-unsaved-workspace]",
      )?.dataset.unsavedWorkspace;
      if (workspace) {
        setMsgIsError(true);
        setMsg(
          t("linkDevice.unfinishedWorkspace", {
            workspace: t(
              workspace === "moments"
                ? "moments.title"
                : "earlyAccess.forumAlias",
            ),
          }),
        );
        return;
      }
      if (pairing) await useAuth.getState().logout("pair");
      else await useAuth.getState().logout();
    } finally {
      leaving.current = false;
      if (pairing) setIssuance(null);
      setBusy(false);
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
      else showNotice("rotationDone");
    } catch (e) {
      if (!ownsSession() || isVerificationCanceled(e)) return;
      if (openRef.current && session === dialogSession.current) {
        setMsgIsError(true);
        setMsg(t("linkDevice.rekeyFailed", { error: errorMessage(e) }));
      } else showNotice("rotationFailed");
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
  const gatewayAddress = phoneUrl
    ? issuedPhoneGateway(phoneUrl)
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
          {cancellation.stopping && unconfirmed ? (
            <p role="alert">{t("linkDevice.reviewDevices")}</p>
          ) : cancellation.stopping ? (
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
    <DialogDescription
      className={
        phoneUrl
          ? "-mr-8 flex flex-wrap items-baseline gap-x-1 text-xs leading-4"
          : "flex flex-wrap items-baseline gap-x-1"
      }
    >
      <span>{t("linkDevice.thisAccount")}</span>
      <code className="shrink-0 font-mono text-foreground/80">
        {myAccountId ? shortId(myAccountId, 12) : "—"}
      </code>
      {user?.username && (
        <span
          dir="auto"
          data-pairing-login=""
          className="min-w-0 select-text font-medium [overflow-wrap:anywhere]"
        >
          {user.username}
        </span>
      )}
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
              aria-describedby="cancel-phone-help"
              onClick={() => cancelInvitation(false)}
            >
              {t("linkDevice.cancelCode")}
            </Button>
            <p className="text-xs text-muted-foreground" id="cancel-phone-help">
              {t("linkDevice.cancelPhoneHint")} {t("linkDevice.gateway")} →{" "}
              {t("linkDevice.reviewGrant")}
            </p>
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
  const syncChoice = (
    <label className="flex items-start gap-2 text-sm" htmlFor="link-sync-all">
      <input
        id="link-sync-all"
        type="checkbox"
        checked={syncAll}
        disabled={
          busy || creatingCode || syncBusy || !!invitation || !!phoneUrl
        }
        onChange={(event) => setSyncAll(event.target.checked)}
        className="mt-0.5 size-4 shrink-0 accent-signal"
      />
      <span>
        <span className="block font-medium">{t("linkDevice.syncAll")}</span>
        <span className="mt-1 block text-xs text-muted-foreground">
          {t("linkDevice.syncAllHint")}
        </span>
      </span>
    </label>
  );
  const stopNotice = waitingForStop
    ? !unconfirmed
      ? t("linkDevice.stopPending")
      : t("linkDevice.unconfirmed") +
        " " +
        t(retryDeadline ? "linkDevice.retryOrWait" : "linkDevice.waitForExpiry")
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
          title={
            welcome || phoneGrant
              ? triggerLabel
              : `${triggerLabel} · ${t("linkDevice.computerPane")} / ${t("linkDevice.webPane")}`
          }
          aria-label={triggerLabel}
        >
          {welcome || phoneGrant ? (
            <Smartphone className="h-4 w-4" />
          ) : (
            <MonitorSmartphone className="h-4 w-4" />
          )}
          {(menuItem || welcome) && <span>{triggerLabel}</span>}
        </Button>
      </DialogTrigger>
      <DialogContent
        data-testid="link-device-dialog"
        className={
          pane === "computer"
            ? "max-w-2xl gap-3 [overflow-wrap:anywhere]"
            : "max-w-lg"
        }
        onOpenAutoFocus={(event) => {
          if (focusExpiry.current && expiryNotice.current) {
            event.preventDefault();
            focusExpiry.current = false;
            expiryNotice.current.focus();
          } else if (returnToPhone.current && phoneButton.current) {
            event.preventDefault();
            if (phoneButton.current.disabled) {
              const pending =
                expiryNotice.current ??
                phoneButton.current.closest<HTMLElement>('[role="dialog"]');
              pending?.focus();
              latePhoneFocus.current = pending;
            } else {
              returnToPhone.current = false;
              phoneButton.current.focus();
            }
          } else if (returnToGenerate.current && generate.current) {
            event.preventDefault();
            if (generate.current.disabled) expiryNotice.current?.focus();
            else {
              returnToGenerate.current = false;
              generate.current.focus();
            }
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
          <DialogTitle>
            {t(code ? "linkDevice.enterCodeHint" : "linkDevice.title")}
          </DialogTitle>
          {accountDescription}
        </DialogHeader>

        <div
          role="group"
          aria-label={t("linkDevice.title")}
          hidden={!!code}
          className="grid grid-cols-3 gap-1 rounded-xl bg-muted p-1 [&[hidden]]:hidden"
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
              className="flex min-h-11 flex-col items-center justify-center gap-1 rounded-lg px-1 py-2 text-xs font-medium text-muted-foreground sm:flex-row sm:gap-2 transition-colors hover:text-foreground aria-pressed:bg-background aria-pressed:text-foreground aria-pressed:shadow-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-60 motion-reduce:transition-none"
              onClick={() => {
                if (id === pane) return;
                // An expired invitation can still deliver a receipt. Leaving
                // its pane retires dismissal authority, even if we return.
                if (activeAttempt.current?.expired)
                  activeAttempt.current = null;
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
        {(pane !== "web" || issuingInvitation || waitingForStop) &&
          protectGateway && (
            <div className="space-y-2 rounded-lg bg-muted p-3 text-sm">
              <p role="status">
                {t(
                  writingGateway
                    ? "common.loading"
                    : "linkDevice.resolveGateway",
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
        {((waitingForStop && !unconfirmed) || issuingInvitation) && (
          <details className="text-sm" data-stop-recovery="">
            <DisclosureSummary className="cursor-pointer py-1">
              {t("linkDevice.stopRecovery")}
            </DisclosureSummary>
            <p className="mb-2">{t("linkDevice.recoverSession")}</p>
            <Button
              variant="outline"
              disabled={protectGateway || busy || syncBusy}
              onClick={(event) => void signOut("recover", event.currentTarget)}
            >
              {t("sidebar.signOut")}
            </Button>
          </details>
        )}
        {!sourceReady && pane !== "sync" && (
          <p role="status" className="text-sm">
            {t("contactVisibility.initializing")}
          </p>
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
                  {stopNotice ??
                    t(
                      phoneInvalidated
                        ? "linkDevice.invalidated"
                        : "linkDevice.phoneExpired",
                    )}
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
                  !sourceReady ||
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
                  [
                    gatewayUnverified && "link-gateway-unverified",
                    gatewayEdited && "link-gateway-draft",
                    gateway &&
                      (!gateway.running || needsGatewayRestart(gateway)) &&
                      "link-gateway-status",
                  ]
                    .filter(Boolean)
                    .join(" ") || undefined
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
              ownsPanel={ownsPanel}
              panel={gatewayPanel}
              refresh={refreshGateway}
              writing={gatewayWrite}
              setWriting={setWritingGateway}
              phoneGrant={phoneGrant}
              snapshot={gateway}
              checkingGrants={checkingGrants}
              revoked={revoked}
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
              issuing={creatingCode || busy}
              setBusy={(next) => {
                if (ownsPanel()) setGatewayBusy(next);
              }}
              draft={gatewayDraft}
              setDraft={(next) => {
                if (!isIssuing() && !leaving.current)
                  setGatewayDraft(gatewayChanges(next, gateway));
              }}
              clearSaved={(saved) => {
                if (ownsPanel()) {
                  setExpiredRoot(undefined);
                  setPhoneInvalidated(false);
                }
                clearGatewayDraft(saved);
              }}
            />
          )}
        </div>
        <div
          id="link-pane-computer"
          hidden={pane !== "computer"}
          className="space-y-3"
        >
          {codeExpired && (
            <p
              role="status"
              ref={computerExpiry}
              tabIndex={-1}
              className="text-sm"
            >
              {stopNotice ??
                t(
                  computerInvalidated
                    ? "linkDevice.invalidated"
                    : "linkDevice.codeExpired",
                )}
            </p>
          )}
          {code ? (
            <section ref={activeInvitation} className="space-y-3">
              <div className="grid items-center gap-4 rounded-xl bg-primary/5 p-4 sm:grid-cols-[auto_minmax(0,1fr)] sm:gap-6">
                <div
                  className="justify-self-center overflow-hidden rounded-lg bg-white"
                  data-testid="computer-qr"
                >
                  <QRCodeSVG value={code} size={198} marginSize={4} />
                </div>
                <div className="min-w-0 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-1 text-sm">
                    <span className="font-medium">
                      {t("memberProfile.deviceId")}{" "}
                      <bdi className="select-text break-all font-mono text-xs">
                        {myDeviceId}
                      </bdi>
                    </span>
                    {countdown}
                  </div>
                  <button
                    type="button"
                    onClick={() => void copyCode()}
                    title={t("common.copy")}
                    aria-label={
                      t("common.copy") + " · " + t("linkDevice.pairingCode")
                    }
                    aria-describedby="computer-pairing-code"
                    className="group flex w-full items-center justify-center gap-3 rounded-lg border border-primary/20 bg-background px-2 py-3 hover:border-primary"
                  >
                    <span
                      dir="ltr"
                      id="computer-pairing-code"
                      data-testid="pairing-code"
                      className="min-w-0 whitespace-pre-line font-mono text-base font-semibold leading-relaxed tracking-wider text-signal sm:text-xl"
                    >
                      {code
                        .match(/.{1,16}/g)
                        ?.map((line) => line.replace(/(.{4})(?=.)/g, "$1 "))
                        .join("\n")}
                    </span>
                    {copyStatus === "copied" ? (
                      <Check
                        aria-hidden="true"
                        className="size-4 shrink-0 text-verified"
                      />
                    ) : (
                      <Copy
                        aria-hidden="true"
                        className="size-4 shrink-0 text-muted-foreground group-hover:text-foreground"
                      />
                    )}
                  </button>
                  {copyStatus && (
                    <p
                      role={copyStatus === "failed" ? "alert" : "status"}
                      className={
                        copyStatus === "failed"
                          ? "text-sm text-destructive"
                          : "text-sm text-verified"
                      }
                    >
                      {t(
                        copyStatus === "failed"
                          ? "common.copyFailed"
                          : "common.copied",
                      )}
                    </p>
                  )}
                  <p className="text-sm leading-relaxed text-muted-foreground">
                    {t("linkDevice.qrHint")}
                  </p>
                </div>
              </div>
              <div className="flex flex-wrap items-center justify-end gap-3">
                <p className="min-w-0 flex-[1_1_16rem] text-sm">
                  {t("linkDevice.showOnOther")}
                </p>
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => cancelInvitation(false)}
                >
                  {t("linkDevice.cancelCode")}
                </Button>
              </div>
              {!!invitation.unmapped && (
                <p role="status" className="text-sm text-muted-foreground">
                  {t("linkDevice.draftsUnmapped", {
                    count: invitation.unmapped,
                  })}
                </p>
              )}
            </section>
          ) : (
            <>
              <section className="grid items-start gap-4 sm:grid-cols-2 sm:gap-6">
                <div className="min-w-0 space-y-3">
                  <h3 className="font-display text-lg font-semibold tracking-tight">
                    {t("linkDevice.addComputer")}
                  </h3>
                  <div
                    data-testid="link-source-identity"
                    className="flex items-start gap-3 rounded-lg bg-muted/60 p-3 text-sm"
                  >
                    <Monitor
                      aria-hidden="true"
                      className="mt-0.5 size-5 shrink-0 text-primary"
                    />
                    <div className="min-w-0 space-y-1">
                      {user?.username && (
                        <p className="font-medium">
                          {t("linkDevice.sourceLoginName", {
                            login: user.username,
                          })}
                        </p>
                      )}
                      {user?.display_name?.trim() && (
                        <p>
                          {t("linkDevice.sourceNickname", {
                            nickname: user.display_name,
                          })}
                        </p>
                      )}
                      <p className="text-xs text-muted-foreground">
                        {t("memberProfile.deviceId")}{" "}
                        <bdi className="select-text break-all font-mono text-xs">
                          {myDeviceId}
                        </bdi>
                      </p>
                    </div>
                  </div>
                  <p className="text-sm text-muted-foreground">
                    {t("linkDevice.computerHint")}
                  </p>
                </div>
                <div className="min-w-0 space-y-3">
                  {syncChoice}
                  <p className="text-sm text-muted-foreground">
                    {t("linkDevice.beforeCode")}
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
                    className="h-auto min-h-10 w-full whitespace-normal px-4"
                    ref={generate}
                    data-testid="link-show-code"
                    disabled={
                      !sourceReady ||
                      needsPolicy ||
                      waitingForStop ||
                      creatingCode ||
                      busy ||
                      syncBusy
                    }
                    aria-busy={creatingCode && !creatingPhone && !signingOut}
                    onClick={() => void showCode()}
                  >
                    {creatingCode && !creatingPhone && !signingOut && (
                      <Loader2
                        aria-hidden="true"
                        className="h-4 w-4 animate-spin motion-reduce:animate-none"
                      />
                    )}
                    {!creatingCode && (
                      <QrCode className="size-4" aria-hidden="true" />
                    )}
                    {t(
                      creatingCode && !creatingPhone && !signingOut
                        ? "common.loading"
                        : "linkDevice.showCode",
                    )}
                  </Button>
                </div>
              </section>
              <details className="border-t pt-2 text-sm" key={pane}>
                <DisclosureSummary className="cursor-pointer py-1.5 font-medium text-primary">
                  {t("linkDevice.receiveAccount")}
                </DisclosureSummary>
                <p className="my-2 text-sm">{t("linkDevice.signOutHint")}</p>
                <Button
                  variant="outline"
                  data-testid="sign-out-to-pair"
                  aria-busy={signingOut}
                  className="h-auto min-h-10 whitespace-normal"
                  disabled={
                    protectGateway ||
                    waitingForStop ||
                    busy ||
                    syncBusy ||
                    creatingCode
                  }
                  onClick={(event) => void signOut("pair", event.currentTarget)}
                >
                  <LogOut aria-hidden="true" />
                  {t(
                    signingOut ? "common.loading" : "linkDevice.signOutToPair",
                  )}
                </Button>
              </details>
            </>
          )}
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
              .filter((device) => !revoked.has(device.device_id))
              .map((device) => (
                <div
                  key={device.device_id}
                  className="space-y-1 border-t pt-2 text-xs leading-relaxed"
                >
                  <PairingDevice
                    hints={hints}
                    id={device.device_id}
                    directory={directory}
                  />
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
                        hints={hints}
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
                              hints={hints}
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
// Accept the desktop-issued subset of scannedInvitation in pwa/src/app.ts.
// Only the site selector can change the app origin. The chat target is appended
// later by this view. Trust and certificate checks remain on the receiving app.
function issuedPhoneGateway(url: string) {
  if (url.length > 2304) return "";
  const fields =
    /^https:\/\/[^/]+\/mesh-talk\/pwa\/#link=[a-f0-9]{32}(?:\.[a-f0-9]{64}){3}\.(https:\/\/[^/?#&]+)(?:&tls=(?:none|1\.[vu]\.(\d{1,12})\.(\d{1,12})\.[a-f0-9]{64}))?(?:&ca=[a-f0-9]{64}\.[A-Za-z0-9_-]{400,1024})?$/.exec(
      url,
    );
  if (!fields || (fields[2] && Number(fields[2]) >= Number(fields[3])))
    return "";
  return trustedOrigin(fields[1]) === fields[1] ? fields[1] : "";
}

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
  ownsPanel,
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
  checkingGrants,
  revoked,
  snapshot,
  setValue,
  busy,
  issuing,
  setBusy,
  draft,
  setDraft,
  clearSaved,
}: {
  ownsPanel: () => boolean;
  owner: string;
  writing: React.RefObject<Promise<unknown> | null>;
  setWriting: (value: boolean) => void;
  refresh: React.RefObject<(() => Promise<void>) | null>;
  panel: React.RefObject<HTMLDetailsElement | null>;
  phoneGrant?: string;
  directory?: DeviceDirectory;
  onDisclosure: (visible: boolean) => void;
  checkingGrants: boolean;
  revoked: ReadonlySet<string>;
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
  // The directory observer needs a snapshot. Cover the initial read and
  // explicit refreshes before any grant rows exist. This flag alone never
  // starts work, and is reset immediately before each read.
  useLayoutEffect(
    () =>
      subscribeDocumentInvalidation(owner, () => {
        if (panel.current?.open) reread.current = true;
      }),
    [owner, panel],
  );
  useImperativeHandle(refresh, () => async () => {
    // An imperative open also queues a toggle event for this same visit.
    expanded.current = !!panel.current?.open;
    if (busy) reread.current = true;
    else await update();
  });
  useEffect(() => {
    if (phoneGrant && panel.current) panel.current.open = true;
  }, [phoneGrant, panel]);
  const value = snapshot && {
    ...snapshot,
    ...draft,
    phones: snapshot.phones?.filter((id) => !revoked.has(id)),
  };
  const hints = deviceIdHints(value?.phones ?? []);
  const sites =
    draft.sites ?? (snapshot?.origin || productionOrigin).split(",");
  const origins = sites.map(trustedOrigin);
  const uniqueOrigins = new Set(origins);
  const valid =
    origins.every(Boolean) &&
    uniqueOrigins.size === origins.length &&
    origins.join(",").length <= 2048;
  const [rejectedEdit, setRejectedEdit] = useState(false);
  // Reject the entire change. Do not store any part of an invitation or
  // discard the last safe edit when a private link is pasted over it.
  const acceptEdit = (next: string) => {
    const forbidden = /[#?@%=&]/.test(next) || !!pairingCode(next);
    setRejectedEdit(forbidden);
    return !forbidden;
  };
  const setSites = (sites: string[]) => {
    setRejectedEdit(false);
    setDraft({ ...draft, sites });
  };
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
  const [notice, setNotice] = useState<
    | string
    | {
        device: string;
        phones: GatewaySettings["phones"];
        message: string;
      }
  >("");
  // A removal result describes only the inventory that confirmed it.
  // A changed or unavailable list must never inherit an earlier success.
  const currentNotice =
    typeof notice === "string"
      ? notice
      : notice.phones === snapshot?.phones &&
          (!notice.phones?.includes(notice.device) ||
            !revoked.has(notice.device))
        ? notice.message
        : "";
  const [mismatch, setMismatch] = useState(false);
  const [selected, select] = useState("");
  const previousDevice = useRef("");
  useLayoutEffect(() => {
    if (!busy && selected && !value?.phones?.includes(selected)) select("");
  }, [busy, selected, value?.phones]);
  useEffect(() => {
    const root = panel.current;
    if (!root?.open || busy) return;
    // A delayed result may have reopened a panel the user collapsed.
    // Keep their position on the summary or elsewhere in the dialog.
    if (
      previousDevice.current &&
      document.activeElement !== document.body &&
      document.activeElement !== root.closest('[role="dialog"]') &&
      !root.querySelector("[data-web-grants]")?.contains(document.activeElement)
    ) {
      previousDevice.current = selected;
      return;
    }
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
    // Bound a burst to one follow-up. A second superseded result can
    // still describe the settings, but cannot authorize grant actions.
    if (document.hidden || isNativeWindowMinimized())
      throw new Error(t("linkDevice.gatewayUnknown"));
    reread.current = false;
    const fresh = await chat.phoneGatewaySettings(owner, undefined);
    return reread.current ? { ...fresh, phones: undefined } : fresh;
  }
  function revealResult(source: HTMLDetailsElement | null) {
    if (!source || source !== panel.current || !ownsPanel() || source.open)
      return;
    // Consume the toggle so another read cannot clear the result.
    expanded.current = true;
    source.open = true;
  }
  async function revoke(device: string) {
    if (checkingGrants || writeDisabled || !value?.phones?.includes(device))
      return;
    const sourcePanel = panel.current;
    setBusy(true);
    setNotice("");
    try {
      await write(() => chat.revokePhoneAccess(owner, device));
      select("");
      setValue(undefined);
      const current = await read();
      setValue(current);
      const result = t(
        current.phones?.includes(device)
          ? "linkDevice.gatewayStillActive"
          : current.phones
            ? "linkDevice.gatewayRemoved"
            : "linkDevice.gatewayUnknown",
      );
      setNotice({
        device,
        phones: current.phones,
        message: t("memberProfile.deviceId") + " " + device + " · " + result,
      });
      revealResult(sourcePanel);
    } catch (error) {
      if (!isVerificationCanceled(error)) {
        setNotice(errorMessage(error));
        revealResult(sourcePanel);
      }
    } finally {
      setBusy(false);
    }
  }
  async function update(change?: [string, string]) {
    if (busy || (change && issuing)) return;
    const sourcePanel = panel.current;
    const initiator = document.activeElement;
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
        revealResult(sourcePanel);
        return;
      }
      setValue(saved);
      if (canRetryGateway(saved)) revealResult(sourcePanel);
      if (!change && phoneGrant && saved.phones?.includes(phoneGrant))
        select(phoneGrant);
      if (change) {
        if (change[0]) clearSaved(draft);
        setNotice(t("linkDevice.gatewaySaved"));
        if (
          needsGatewayRestart(saved) &&
          sourcePanel &&
          sourcePanel === panel.current &&
          ownsPanel() &&
          (document.activeElement === document.body ||
            document.activeElement === initiator ||
            document.activeElement === sourcePanel.closest('[role="dialog"]'))
        ) {
          const summary = sourcePanel.querySelector("summary");
          summary?.focus();
          summary?.scrollIntoView?.({ block: "center" });
        }
      }
    } catch (error) {
      if (!change) setValue(undefined);
      if (!isVerificationCanceled(error)) {
        setNotice(errorMessage(error));
        revealResult(sourcePanel);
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
          id="link-gateway-status"
          data-gateway-status=""
          role="status"
          className={
            restart || !snapshot?.running
              ? "rounded-md bg-muted px-3 py-2 text-sm font-medium"
              : "text-sm text-muted-foreground"
          }
        >
          {status}
          {snapshot &&
            !snapshot.running &&
            !unverified &&
            canRetryGateway(snapshot) &&
            ` · ${t("linkDevice.gateway")} → ${t("contactVisibility.retry")}`}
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
              {rejectedEdit && (
                <p role="alert">{t("linkDevice.rejectPrivateLink")}</p>
              )}
              <label>
                {t("linkDevice.gatewayHost")}
                <Input
                  value={value.host}
                  disabled={writeDisabled}
                  placeholder="computer.local"
                  autoComplete="off"
                  onChange={(e) => {
                    if (acceptEdit(e.target.value))
                      setDraft({ ...draft, host: e.target.value });
                  }}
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
                      onChange={(e) => {
                        const next = e.target.value;
                        if (acceptEdit(next))
                          setSites(
                            sites.map((entry, i) =>
                              i === index ? next : entry,
                            ),
                          );
                      }}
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
                  disabled={
                    writeDisabled ||
                    rejectedEdit ||
                    !value.host.trim() ||
                    !valid
                  }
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
          <section
            className="mt-3 space-y-2 border-t pt-3"
            data-web-grants=""
            aria-busy={checkingGrants}
          >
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
                      hints={hints}
                      id={device}
                      directory={directory}
                      grant
                      confirming={selected === device}
                    />
                    {selected !== device && (
                      <Button
                        disabled={writeDisabled || checkingGrants}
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
                        disabled={writeDisabled || checkingGrants}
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
          {busy || checkingGrants
            ? t("common.loading")
            : value?.running && !value.phones && !restart
              ? [
                  t("linkDevice.gatewayUnknown"),
                  typeof notice === "string" && notice,
                ]
                  .filter(Boolean)
                  .join(" ")
              : currentNotice}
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
