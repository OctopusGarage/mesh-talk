import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useState } from "react";
import { hasReconnectingPresence, usePresence } from "@/store/presence";
import {
  Activity,
  Copy,
  FileText,
  FolderOpen,
  Info,
  Radar,
  RefreshCw,
  ShieldAlert,
  Trash2,
  Wifi,
  WifiOff,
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
import { Badge } from "@/components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { IdentityGlyph, PresenceDot } from "@/components/identity";
import { OfflineConnectDialog } from "./OfflineConnectDialog";
import { formatAgo, formatTime, shortId } from "@/lib/format";
import { isContactPeer } from "@/lib/contactVisibility";
import { peerAccountKey } from "@/lib/rosterProjection";
import { useChat } from "@/store/chat";
import { CONNECTION_LABEL, connectionState } from "./connectionState";
import { useCopyFeedback } from "./useCopyFeedback";
import { useDiagnosticsController } from "./diagnostics/useDiagnosticsController";
import { HostResourceMonitor } from "./diagnostics/HostResourceMonitor";
import type {
  DiagNetworkInfo,
  DiagPeerInfo,
  PresenceMap,
  RelayDiagnostics,
} from "@/lib/types";

/** A peer seen within this window reads as "online" (breathing teal). */
const ONLINE_SECS = 30;
const EMPTY_PRESENCE: PresenceMap = {};

/** A monospace value that copies itself to the clipboard when clicked. */
function CopyValue({ value, label }: { value: string; label?: string }) {
  const { t } = useTranslation();
  const { status: copyStatus, copy } = useCopyFeedback();
  return (
    <button
      type="button"
      onClick={() => void copy(() => navigator.clipboard.writeText(value))}
      title={t("common.copy")}
      className="group inline-flex max-w-full items-center gap-1 font-mono text-xs hover:text-foreground"
    >
      <span className="truncate">{label ?? value}</span>
      <Copy className="h-3 w-3 shrink-0 opacity-40 group-hover:opacity-100" />
      {copyStatus && (
        <span
          role={copyStatus === "failed" ? "alert" : "status"}
          className={
            copyStatus === "failed"
              ? "text-[10px] text-destructive"
              : "text-[10px] text-signal"
          }
        >
          {t(copyStatus === "failed" ? "common.copyFailed" : "common.copied")}
        </span>
      )}
    </button>
  );
}

/** A boxed section with a display-font heading + icon. */
function Panel({
  icon,
  title,
  action,
  children,
}: {
  icon: React.ReactNode;
  title: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="space-y-2 rounded-lg border bg-card/40 p-3">
      <div className="flex items-center justify-between gap-2">
        <h3 className="flex items-center gap-2 font-display text-sm font-semibold tracking-tight">
          <span className="text-signal">{icon}</span>
          {title}
        </h3>
        {action}
      </div>
      {children}
    </section>
  );
}

export function DiagnosticsDialog({
  open: controlledOpen,
  onOpenChange,
  onCloseAutoFocus,
  initialTab = "overview",
}: {
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onCloseAutoFocus?: (event: Event) => void;
  initialTab?: "overview" | "peers" | "logs" | "help";
} = {}) {
  const { t } = useTranslation();
  const ready = useChat((s) => s.ready);
  const bootFailed = useChat((s) => s.bootFailed);
  const [internalOpen, setInternalOpen] = useState(false);
  const open = controlledOpen ?? internalOpen;
  const setOpen = onOpenChange ?? setInternalOpen;
  const {
    info,
    peers,
    log,
    env,
    networkLoading,
    networkError,
    environmentLoading,
    environmentError,
    peersLoading,
    peersError,
    logTail,
    error,
    rescanned,
    loadNetwork,
    loadEnvironment,
    rescan,
    revealLogs,
    logAction,
    copyLogTail,
    showLogTail,
    saveLogTail,
    clearLog,
    dismissError,
  } = useDiagnosticsController(open, t);

  // Group discovered peers by account (devices sharing an account_id are one user).
  const grouped = new Map<string, DiagPeerInfo[]>();
  const solo: DiagPeerInfo[] = [];
  for (const p of peers) {
    if (p.account_id) {
      const arr = grouped.get(p.account_id) ?? [];
      arr.push(p);
      grouped.set(p.account_id, arr);
    } else {
      solo.push(p);
    }
  }
  const presenceMap = usePresence((s) => (open ? s.map : EMPTY_PRESENCE));
  const onlineAccounts = new Set(
    peers
      .filter(
        (p) =>
          isContactPeer(p) &&
          presenceMap[peerAccountKey(p)]?.online &&
          p.account_id !== info?.account_id,
      )
      .map(peerAccountKey),
  ).size;
  const connection = connectionState({
    bootFailed,
    ready,
    noNetwork: info !== null && info.interfaces.length === 0,
    onlinePeople: onlineAccounts,
    reconnecting: hasReconnectingPresence(presenceMap, info?.account_id),
  });

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {controlledOpen === undefined && (
        <DialogTrigger asChild>
          <Button
            variant="ghost"
            data-testid="sidebar-nav-connection"
            title={t("diagnostics.trigger")}
            aria-label={t("redesign.connection")}
            className="h-10 w-full justify-start gap-3 px-3 text-muted-foreground hover:text-foreground"
          >
            <Radar className="h-4 w-4" />
            <span>{t("redesign.connection")}</span>
          </Button>
        </DialogTrigger>
      )}
      <DialogContent
        onCloseAutoFocus={onCloseAutoFocus}
        frame="report"
        data-testid="diagnostics-dialog"
      >
        <DialogHeader>
          <DialogTitle>{t("redesign.connection")}</DialogTitle>
          <DialogDescription>{t("diagnostics.description")}</DialogDescription>
        </DialogHeader>
        <div
          data-testid="diagnostics-status"
          role="status"
          className="flex items-center gap-2 rounded-md border bg-muted/40 px-3 py-2 text-sm"
        >
          {connection === "starting" || connection === "searching" ? (
            <Loader2
              className="h-4 w-4 animate-spin text-signal motion-reduce:animate-none"
              aria-hidden="true"
            />
          ) : (
            <span
              aria-hidden="true"
              className={`h-2 w-2 shrink-0 rounded-full ${connection === "failed" ? "bg-destructive" : connection === "ready" ? "bg-signal" : connection === "no-network" || connection === "reconnecting" ? "bg-attention" : "bg-muted-foreground"}`}
            />
          )}
          <span
            className={`font-medium ${connection === "no-network" ? "text-attention" : ""}`}
          >
            {t(CONNECTION_LABEL[connection])}
          </span>
          {connection === "ready" && (
            <span className="ml-auto text-xs text-muted-foreground">
              {t("sidebar.peopleOnLan", { count: onlineAccounts })}
            </span>
          )}
        </div>
        {error && (
          <div
            role="alert"
            data-testid="diagnostics-action-error"
            className="flex items-start justify-between gap-3 rounded-md border border-destructive/35 bg-destructive/5 px-3 py-2 text-sm text-destructive"
          >
            <span>{t("diagnostics.actionFailed", { error })}</span>
            <button
              type="button"
              onClick={dismissError}
              className="shrink-0 font-medium underline underline-offset-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("common.dismiss")}
            </button>
          </div>
        )}

        <Tabs defaultValue={initialTab} className="w-full">
          <TabsList className="grid w-full grid-cols-4">
            <TabsTrigger
              value="overview"
              data-testid="diagnostics-tab-overview"
            >
              {t("diagnostics.tabOverview")}
            </TabsTrigger>
            <TabsTrigger value="peers" data-testid="diagnostics-tab-peers">
              {t("diagnostics.tabPeers")}
              <Badge className="ml-1.5 bg-muted text-muted-foreground">
                {peers.length}
              </Badge>
            </TabsTrigger>
            <TabsTrigger value="logs" data-testid="diagnostics-tab-logs">
              {t("diagnostics.tabLogs")}
            </TabsTrigger>
            <TabsTrigger value="help" data-testid="diagnostics-tab-help">
              {t("diagnostics.tabHelp")}
            </TabsTrigger>
          </TabsList>

          <div className="max-h-[60vh] overflow-y-auto overscroll-contain pr-0.5">
            {/* Overview: this device + environment */}
            <TabsContent value="overview" className="space-y-4">
              <Panel
                icon={<Activity className="h-4 w-4" />}
                title={t("diagnostics.resources.title")}
              >
                {open && <HostResourceMonitor />}
                {(env?.desktop_ready_ms != null ||
                  env?.initial_interface_ms != null) && (
                  <section className="grid gap-1 border-t border-border/65 pt-2">
                    <h4 className="text-xs font-medium">
                      {t("diagnostics.resources.sections.startup")}
                    </h4>
                    {env?.desktop_ready_ms != null && (
                      <p className="text-xs text-muted-foreground tabular-nums">
                        {t("diagnostics.resources.startup", {
                          ms: env.desktop_ready_ms,
                        })}
                      </p>
                    )}
                    {env?.initial_interface_ms != null && (
                      <p className="text-xs text-muted-foreground tabular-nums">
                        {t("diagnostics.resources.presentation", {
                          ms: env.initial_interface_ms,
                        })}
                      </p>
                    )}
                  </section>
                )}
              </Panel>
              <Panel
                icon={<Wifi className="h-4 w-4" />}
                title={t("diagnostics.thisDevice")}
              >
                {info ? (
                  <dl className="grid grid-cols-[auto,1fr] gap-x-4 gap-y-1.5 text-sm">
                    <dt className="text-muted-foreground">
                      {t("diagnostics.name")}
                    </dt>
                    <dd className="truncate">{info.own_name || "—"}</dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.fingerprint")}
                    </dt>
                    <dd>
                      <CopyValue value={info.own_user_id} />
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.account")}
                    </dt>
                    <dd>
                      <CopyValue value={info.account_id} />
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.listenPort")}
                    </dt>
                    <dd className="font-mono text-xs">
                      {info.listen_tcp_port}
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.discoveryPort")}
                    </dt>
                    <dd className="font-mono text-xs">{info.discovery_port}</dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.multicastGroup")}
                    </dt>
                    <dd className="font-mono text-xs">
                      {info.multicast_group}
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.interfaces")}
                    </dt>
                    <dd className="flex flex-wrap gap-2">
                      {info.interfaces.length === 0 ? (
                        <span className="text-xs text-muted-foreground">
                          {t("diagnostics.noneFound")}
                        </span>
                      ) : (
                        info.interfaces.map((ip) => (
                          <CopyValue key={ip} value={ip} />
                        ))
                      )}
                    </dd>
                  </dl>
                ) : networkLoading ? (
                  <p role="status" className="text-sm text-muted-foreground">
                    {t("diagnostics.loading")}
                  </p>
                ) : networkError ? (
                  <div
                    role="alert"
                    className="space-y-2 text-sm text-destructive"
                  >
                    <p>
                      {t("diagnostics.networkLoadFailed", {
                        error: networkError,
                      })}
                    </p>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => void loadNetwork()}
                    >
                      {t("contactVisibility.retry")}
                    </Button>
                  </div>
                ) : (
                  <p className="text-sm text-muted-foreground">
                    {t("diagnostics.nodeNotReady")}
                  </p>
                )}
              </Panel>

              <Panel
                icon={<Info className="h-4 w-4" />}
                title={t("diagnostics.environment")}
              >
                {env ? (
                  <dl className="grid grid-cols-[auto,1fr] gap-x-4 gap-y-1.5 text-sm">
                    <dt className="text-muted-foreground">
                      {t("diagnostics.appVersion")}
                    </dt>
                    <dd>
                      <CopyValue value={env.app_version} />
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.platform")}
                    </dt>
                    <dd>
                      <CopyValue
                        value={`${env.os}/${env.arch} (${env.target}, ${env.build_profile})`}
                      />
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.dataDir")}
                    </dt>
                    <dd>
                      <CopyValue value={env.data_dir} />
                    </dd>
                    <dt className="text-muted-foreground">
                      {t("diagnostics.logsDir")}
                    </dt>
                    <dd>
                      <CopyValue value={env.logs_dir} />
                    </dd>
                  </dl>
                ) : environmentLoading ? (
                  <p role="status" className="text-sm text-muted-foreground">
                    {t("diagnostics.loading")}
                  </p>
                ) : environmentError ? (
                  <div
                    role="alert"
                    className="space-y-2 text-sm text-destructive"
                  >
                    <p>
                      {t("diagnostics.environmentLoadFailed", {
                        error: environmentError,
                      })}
                    </p>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => void loadEnvironment()}
                    >
                      {t("contactVisibility.retry")}
                    </Button>
                  </div>
                ) : (
                  <p className="text-sm text-muted-foreground">
                    {t("diagnostics.nodeNotReady")}
                  </p>
                )}
              </Panel>
            </TabsContent>

            {/* Peers: discovered roster */}
            <TabsContent value="peers" className="space-y-4">
              <Panel
                icon={<Radar className="h-4 w-4" />}
                title={t("diagnostics.discoveredPeers")}
                action={
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void rescan()}
                    title={t("diagnostics.rescanHint")}
                  >
                    <RefreshCw className="h-3.5 w-3.5" />
                    {rescanned
                      ? t("diagnostics.rescanned")
                      : t("diagnostics.rescan")}
                  </Button>
                }
              >
                {peersLoading && peers.length === 0 && (
                  <p role="status" className="text-sm text-muted-foreground">
                    {t("diagnostics.loading")}
                  </p>
                )}
                {peersError && (
                  <p role="alert" className="text-sm text-destructive">
                    {t("diagnostics.peersLoadFailed", { error: peersError })}
                  </p>
                )}
                {!peersLoading && !peersError && peers.length === 0 && (
                  <p className="text-sm text-muted-foreground">
                    {t("diagnostics.noPeers")}
                  </p>
                )}
                <div className="space-y-2">
                  {[...grouped.entries()].map(([acct, devices]) => (
                    <div key={acct} className="rounded-md bg-muted/40 p-2">
                      <div className="mb-1 flex items-center gap-2 text-xs text-muted-foreground">
                        <span>{t("diagnostics.account")}</span>
                        <CopyValue
                          value={acct}
                          label={`${shortId(acct, 12)}…`}
                        />
                        <span>
                          ·{" "}
                          {t("diagnostics.deviceCount", {
                            count: devices.length,
                          })}
                        </span>
                      </div>
                      {devices.map((p) => (
                        <PeerRow key={p.user_id} p={p} />
                      ))}
                    </div>
                  ))}
                  {solo.map((p) => (
                    <div key={p.user_id} className="rounded-md bg-muted/40 p-2">
                      <PeerRow p={p} />
                    </div>
                  ))}
                </div>
              </Panel>

              <Panel
                icon={<Activity className="h-4 w-4" />}
                title={t("diagnostics.activityLog")}
                action={
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={clearLog}
                    disabled={log.length === 0}
                  >
                    <Trash2 className="h-3.5 w-3.5" /> {t("common.clear")}
                  </Button>
                }
              >
                {log.length === 0 ? (
                  <p className="text-sm text-muted-foreground">
                    {t("diagnostics.noActivity")}
                  </p>
                ) : (
                  <ul
                    tabIndex={0}
                    aria-label={t("diagnostics.activityLog")}
                    className="max-h-40 space-y-0.5 overflow-y-auto text-xs"
                  >
                    {log.map((l, i) => (
                      <li key={i} className="flex gap-2">
                        <span className="shrink-0 font-mono text-muted-foreground">
                          {formatTime(l.ts)}
                        </span>
                        <span>{l.text}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </Panel>
            </TabsContent>

            {/* Logs */}
            <TabsContent value="logs" className="space-y-4">
              <Panel
                icon={<FileText className="h-4 w-4" />}
                title={t("diagnostics.logs")}
              >
                <div className="flex flex-wrap gap-2">
                  <Button
                    variant="secondary"
                    size="sm"
                    onClick={() => void revealLogs()}
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    {t("diagnostics.revealLogs")}
                  </Button>
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={logAction === "copy" || logAction === "save"}
                    onClick={() => void copyLogTail()}
                  >
                    <Copy className="h-3.5 w-3.5" />
                    {t("diagnostics.copyLogTail")}
                  </Button>
                  <Button
                    variant="secondary"
                    size="sm"
                    disabled={logAction === "copy" || logAction === "save"}
                    onClick={() => void saveLogTail()}
                  >
                    {t("diagnostics.saveLogTail")}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => void showLogTail()}
                  >
                    {t("diagnostics.showLogTail")}
                  </Button>
                  {logAction && (
                    <p role="status" className="basis-full text-xs">
                      {logAction === "copy"
                        ? t("diagnostics.copyLogTail") + "…"
                        : logAction === "save"
                          ? t("diagnostics.saveLogTail") + "…"
                          : logAction === "copied"
                            ? t("common.copied")
                            : t("diagnostics.summarySaved")}
                    </p>
                  )}
                </div>
                {logTail !== null && (
                  <pre
                    tabIndex={0}
                    role="region"
                    aria-label={t("diagnostics.logs")}
                    className="max-h-48 select-text overflow-auto overscroll-contain whitespace-pre-wrap break-words rounded-md border bg-muted/50 p-2 font-mono text-[11px]"
                  >
                    {logTail || t("diagnostics.logEmpty")}
                  </pre>
                )}
              </Panel>
            </TabsContent>

            {/* Troubleshoot */}
            <TabsContent value="help">
              <Troubleshoot
                info={info}
                loading={networkLoading}
                retry={loadNetwork}
              />
            </TabsContent>
          </div>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}

/** A copyable shell command block, rendered as a mono code block. */
function CommandLine({ cmd }: { cmd: string }) {
  const { t } = useTranslation();
  const { status: copyStatus, copy } = useCopyFeedback();
  return (
    <button
      type="button"
      onClick={() => void copy(() => navigator.clipboard.writeText(cmd))}
      title={t("common.copy")}
      className="group flex w-full items-start gap-2 rounded-md border bg-muted/50 p-2.5 text-left font-mono text-[11px] leading-relaxed hover:bg-muted"
    >
      <span className="min-w-0 flex-1 whitespace-pre-wrap break-all">
        {cmd}
      </span>
      <Copy className="mt-0.5 h-3 w-3 shrink-0 opacity-40 group-hover:opacity-100" />
      {copyStatus && (
        <span
          role={copyStatus === "failed" ? "alert" : "status"}
          className={
            copyStatus === "failed"
              ? "text-[10px] text-destructive"
              : "text-[10px] text-signal"
          }
        >
          {t(copyStatus === "failed" ? "common.copyFailed" : "common.copied")}
        </span>
      )}
    </button>
  );
}

/** Per-OS, port-interpolated firewall allow-rules so peers can find each other on the LAN.
 * Static + copyable (no elevated auto-run): the discovery port is UDP multicast, the listen
 * port is the per-session TCP port. */
function Troubleshoot({
  info,
  loading,
  retry,
}: {
  info: DiagNetworkInfo | null;
  loading: boolean;
  retry: () => void;
}) {
  const { t } = useTranslation();
  const [offlineOpen, setOfflineOpen] = useState(false);
  const udp = info?.discovery_port;
  const tcp = info?.listen_tcp_port;
  const hasPorts = !!udp && !!tcp;
  const noNetwork = info?.interfaces.length === 0;
  const app = "mesh-talk";
  return (
    <Panel
      icon={<ShieldAlert className="h-4 w-4" />}
      title={t("diagnostics.troubleshoot")}
    >
      {!hasPorts && (
        <div role="status" className="space-y-2 text-sm">
          <p>
            {loading
              ? t("diagnostics.loading")
              : t("diagnostics.portsUnavailable")}
          </p>
          <Button
            variant="secondary"
            size="sm"
            disabled={loading}
            onClick={() => retry()}
          >
            {t("contactVisibility.retry")}
          </Button>
        </div>
      )}
      {hasPorts && (
        <p className="text-xs leading-relaxed text-muted-foreground">
          {t("diagnostics.troubleshootHint", { udp, tcp })}
        </p>
      )}
      <Button
        variant="secondary"
        size="sm"
        data-testid="diagnostics-offline-connect"
        onClick={() => setOfflineOpen(true)}
      >
        <WifiOff className="h-3.5 w-3.5" />
        {t("offlineConnect.trigger")}
      </Button>
      <OfflineConnectDialog
        open={offlineOpen}
        onOpenChange={setOfflineOpen}
        noNetwork={noNetwork}
      />
      <div className="space-y-3">
        {hasPorts && (
          <>
            <div className="space-y-1">
              <p className="font-mono text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                Windows
              </p>
              <CommandLine
                cmd={`netsh advfirewall firewall add rule name="${app} UDP discovery" dir=in action=allow protocol=UDP localport=${udp}\nnetsh advfirewall firewall add rule name="${app} TCP" dir=in action=allow protocol=TCP localport=${tcp}`}
              />
            </div>
            <div className="space-y-1">
              <p className="font-mono text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
                Linux (ufw / firewalld)
              </p>
              <CommandLine
                cmd={`sudo ufw allow ${udp}/udp comment '${app} discovery'\nsudo ufw allow ${tcp}/tcp comment '${app}'`}
              />
              <CommandLine
                cmd={`sudo firewall-cmd --add-port=${udp}/udp --permanent\nsudo firewall-cmd --add-port=${tcp}/tcp --permanent\nsudo firewall-cmd --reload`}
              />
            </div>
          </>
        )}
        <div className="space-y-1">
          <p className="font-mono text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
            macOS
          </p>
          <p className="text-xs leading-relaxed text-muted-foreground">
            {t("diagnostics.macosFirewall")}
          </p>
        </div>
      </div>
    </Panel>
  );
}

function RelayDetails({ relay }: { relay: RelayDiagnostics }) {
  const { t } = useTranslation();
  const d = relay.directory;
  return (
    <details className="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]">
      <DisclosureSummary className="cursor-pointer text-foreground">
        {t("diagnostics.paths.title")} ({relay.routes.length})
      </DisclosureSummary>
      <div className="mt-1.5 space-y-1.5 border-l pl-2">
        {relay.routes.map((r) => (
          <div key={r.endpoint + r.gateway} className="flex flex-wrap gap-x-2">
            <span>
              {r.gateway
                ? t("diagnostics.viaGateway")
                : t("diagnostics.paths.direct")}
            </span>
            <bdi className="font-mono">{r.endpoint}</bdi>
            {r.cost_basis && <span>{t("diagnostics.paths.basis")}</span>}
            {r.cost_ms != null && (
              <span>{t("diagnostics.paths.cost", { ms: r.cost_ms })}</span>
            )}
            {r.authenticated_secs != null && (
              <span>
                {t("diagnostics.paths.auth", {
                  age: formatAgo(r.authenticated_secs),
                })}
              </span>
            )}
          </div>
        ))}
        {d && (
          <>
            <p>
              {t("diagnostics.paths.query")} · <bdi>{d.requested}</bdi> ·{" "}
              {formatAgo(d.age_secs)}
            </p>
            {d.failure && (
              <p>
                {t(`diagnostics.paths.${d.failure}`)} × {d.failures}
                {d.retry_secs > 0 && (
                  <> · {t("diagnostics.paths.retry", { secs: d.retry_secs })}</>
                )}
              </p>
            )}
            {d.reply_endpoint && d.reply_age_secs != null && (
              <p>
                {t("diagnostics.paths.reply")} · <bdi>{d.reply_endpoint}</bdi> ·{" "}
                {formatAgo(d.reply_age_secs)}
              </p>
            )}
            {d.ignored_gateway && (
              <p>
                <bdi className="font-semibold">{d.ignored_gateway}</bdi> ·{" "}
                {t("diagnostics.paths.nested")}
              </p>
            )}
          </>
        )}
        {relay.delivery_backoff && <p>{t("diagnostics.paths.backoff")}</p>}
      </div>
    </details>
  );
}

export function PeerRow({ p }: { p: DiagPeerInfo }) {
  const { t } = useTranslation();
  const status = p.last_seen_secs <= ONLINE_SECS ? "online" : "recent";
  return (
    <div className="flex items-center justify-between gap-2 py-1.5">
      <div className="flex min-w-0 items-center gap-2.5">
        <div className="relative shrink-0">
          <IdentityGlyph
            seed={peerAccountKey(p)}
            kind={p.post_office ? "post-office" : "person"}
            size={28}
            title={p.name}
          />
          <PresenceDot
            status={status}
            size="sm"
            className="absolute -bottom-0.5 -right-0.5"
          />
        </div>
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <span className="truncate font-display text-sm font-semibold tracking-tight">
              {p.name || t("common.unnamed")}
            </span>
            {p.post_office && (
              <Badge className="bg-signal/15 text-signal">
                {t("diagnostics.postOffice")}
              </Badge>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-x-3 text-xs text-muted-foreground">
            <CopyValue value={p.user_id} label={shortId(p.user_id, 12)} />
            {p.via_gateway && <span>{t("diagnostics.viaGateway")}</span>}
            {p.via_office && (
              <span>
                {t("diagnostics.paths.introducer")}
                {p.origin_hops != null && (
                  <> · {t("diagnostics.paths.hops", { hops: p.origin_hops })}</>
                )}
              </span>
            )}
            <CopyValue
              value={`${p.ip.includes(":") ? "[" + p.ip + "]" : p.ip}:${p.tcp_port}`}
            />
            <span>
              {p.routed_latency
                ? t("diagnostics.resources.routedLatency", {
                    ms: p.routed_latency.round_trip_ms,
                    age: p.routed_latency.age_secs,
                  })
                : t("diagnostics.resources.noLatency")}
            </span>
          </div>
          {p.post_office && p.relay && <RelayDetails relay={p.relay} />}
        </div>
      </div>
      <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
        {formatAgo(p.last_seen_secs)}
      </span>
    </div>
  );
}
