import { useMemo, useState, useRef, type RefObject } from "react";
import { motion } from "framer-motion";
import { Hourglass, Check, Plus, Loader2, Users } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogTrigger,
} from "@/components/ui/dialog";
import { preserveNewerFocusOnClose } from "@/components/ui/focus-restoration";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { IdentityCrest } from "@/components/identity";
import { cn } from "@/lib/utils";
import { errorMessage } from "@/lib/error";
import { clientCompatibilityIssue } from "@/lib/clientCompatibility";
import { chat } from "@/lib/api/chat";
import { peerCompatibilityStatus } from "@/lib/clientCompatibility";
import {
  fadeSlideUp,
  listStagger,
  MAX_STAGGER_ITEMS,
  useMotionOK,
} from "@/lib/motion";
import { useChat } from "@/store/chat";
import { useContactPolicy } from "@/store/contactPolicy";
import { visiblePeers } from "@/lib/contactVisibility";
import { channelInviteAccounts } from "./channelMemberProjection";
import { peerAccountKey } from "@/lib/rosterProjection";
import { displayIdentity } from "@/lib/displayIdentity";
import { VirtualRosterList } from "./VirtualRosterList";
import { CompatibilityNotice } from "./CompatibilityNotice";

import {
  type Lifetime,
  defaultLifetime,
  toTemporaryChat,
} from "./temporaryLifetime";
import { TemporaryOptions } from "./TemporaryChat";

export function TemporaryLauncher({ account }: { account?: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return (
    <>
      <Button
        variant="ghost"
        ref={trigger}
        size={account ? "sm" : "icon"}
        className={account ? undefined : "h-8 w-8"}
        title={t("temporary.title")}
        aria-label={t("temporary.title")}
        onClick={() => setOpen(true)}
      >
        <Hourglass className="h-4 w-4" />
        {account && t("temporary.title")}
      </Button>
      {open && (
        <CreateChannelDialog
          temporaryTrigger={trigger}
          initialAccount={account}
          closeTemporary={() => setOpen(false)}
        />
      )}
    </>
  );
}

export function CreateChannelDialog({
  initialAccount,
  closeTemporary,
  temporaryTrigger,
}: {
  temporaryTrigger?: RefObject<HTMLButtonElement | null>;
  initialAccount?: string;
  closeTemporary?: () => void;
}) {
  const { t, i18n } = useTranslation();
  const motionOK = useMotionOK();
  const rawPeers = useChat((s) => s.peers);
  const compatibilityByAccount = useChat((s) => s.compatibilityByAccount ?? {});
  const myAccountId = useChat((s) => s.myAccountId);
  const accounts = useChat((s) => s.accounts);
  const favorites = useChat((s) => s.favorites);
  const contacts = useContactPolicy((s) => s.contacts);
  const loaded = useContactPolicy((s) => s.loaded);
  const policyOwner = useContactPolicy((s) => s.owner);
  const loadFailed = useContactPolicy((s) => s.error === "load");
  const reloadPolicy = useContactPolicy((s) => s.load);
  const peers = useMemo(
    () =>
      loaded
        ? channelInviteAccounts(
            visiblePeers(rawPeers, contacts).filter(
              (peer) => peer.account_id && peer.account_id !== myAccountId,
            ),
          )
        : [],
    [rawPeers, contacts, loaded, myAccountId],
  );
  const animatePeers = motionOK && peers.length <= MAX_STAGGER_ITEMS;
  const createChannel = useChat((s) => s.createChannel);
  const refreshRoster = useChat((s) => s.refreshRoster);
  const setCompatibilityNotice = useChat((s) => s.setCompatibilityNotice);
  const setCompatibilityIssues = useChat((s) => s.setCompatibilityIssues);

  const [lifetime, setLifetime] = useState<Lifetime>(() =>
    closeTemporary ? { ...defaultLifetime, mode: "idle" } : defaultLifetime,
  );
  const temporary = toTemporaryChat(lifetime);
  const [open, setOpen] = useState(!!closeTemporary);
  // Freeze the suggestion for this form, including retries. Never publish
  // local aliases or a message excerpt as a default shared title.
  const suggestTitle = () =>
    t("temporary.title") +
    " · " +
    new Intl.DateTimeFormat(i18n.language, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    }).format(new Date());
  const [suggestion, setSuggestion] = useState(() =>
    closeTemporary ? suggestTitle() : "",
  );
  const [name, setName] = useState<string | null>(null);
  const title = name?.trim() || suggestion;
  const [selected, setSelected] = useState<Record<string, boolean>>(() =>
    initialAccount ? { [initialAccount]: true } : {},
  );
  const [busy, setBusy] = useState(false);
  const inviteHeading = useRef<HTMLDivElement>(null);
  const [createError, setCreateError] = useState<string | null>(null);
  const [compatibilityIssue, setCompatibilityIssue] =
    useState<ReturnType<typeof clientCompatibilityIssue>>(null);

  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const edited =
    !!name?.trim() ||
    lifetime.mode !== (closeTemporary ? "idle" : "normal") ||
    lifetime.duration !== defaultLifetime.duration ||
    lifetime.cap !== defaultLifetime.cap ||
    lifetime.until !== defaultLifetime.until ||
    Object.entries(selected).some(
      ([id, checked]) => checked !== (id === initialAccount),
    ) ||
    (!!initialAccount && !selected[initialAccount]);
  const close = () => {
    setConfirmDiscard(false);
    setOpen(false);
    setName(null);
    setSuggestion("");
    setSelected({});
    setLifetime(defaultLifetime);
    setCreateError(null);
    setCompatibilityIssue(null);
    closeTemporary?.();
  };
  const requestClose = () => {
    if (busy) return;
    if (edited) setConfirmDiscard(true);
    else close();
  };
  const toggle = (id: string) => setSelected((s) => ({ ...s, [id]: !s[id] }));
  const ids = peers
    .filter((p) => selected[peerAccountKey(p)])
    .map(peerAccountKey);
  const selectedCount = ids.length;
  // Never silently turn a group into a pair when a selected contact disappears.
  const missingSelection =
    Object.values(selected).filter(Boolean).length !== selectedCount;

  const submit = async () => {
    const rule = toTemporaryChat(lifetime);
    if (rule === null) {
      // Time may have crossed the chosen deadline since the last render.
      // Refresh inline validation without a timer or clearing the user's input.
      setLifetime({ ...lifetime });
      return;
    }
    if (
      !title ||
      ids.length === 0 ||
      missingSelection ||
      (closeTemporary && !rule)
    )
      return;
    setCreateError(null);
    setBusy(true);
    try {
      const probe = chat.checkChannelInviteCompatibility;
      if (probe) {
        try {
          const checks = await probe(ids);
          const failed = checks.find((check) => check.status !== "supported");
          if (failed) {
            const detail =
              failed.status === "offline"
                ? "account invitation compatibility: offline or unreachable"
                : failed.status === "outdated"
                  ? "account invitation compatibility: capability unavailable; update the invited client"
                  : "account invitation compatibility: capability unavailable";
            const issue = clientCompatibilityIssue({
              kind: "compatibility",
              message: detail,
            });
            setCompatibilityIssue(issue);
            setCompatibilityNotice(issue);
            if (issue) setCompatibilityIssues([failed.account_id], issue);
            throw new Error(detail);
          }
        } catch (error) {
          if (clientCompatibilityIssue(error)) throw error;
          // Creation performs its own authoritative check when preflight is unavailable.
        }
      }
      const created = await (rule
        ? createChannel(title, ids, rule)
        : createChannel(title, ids));
      if (!created) return;
      close();
    } catch (error) {
      const issue = clientCompatibilityIssue(error);
      setCompatibilityIssue(issue);
      setCompatibilityNotice(issue);
      if (issue) setCompatibilityIssues(ids, issue);
      setCreateError(
        issue
          ? t("createChannel.compatibilityError")
          : t("createChannel.failed", { error: errorMessage(error) }),
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (busy) return;
        if (next) setOpen(true);
        else requestClose();
      }}
    >
      {!closeTemporary && (
        <DialogTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            className="h-8 w-8"
            title={t("createChannel.trigger")}
            aria-label={t("createChannel.trigger")}
          >
            <Plus className="h-4 w-4" />
          </Button>
        </DialogTrigger>
      )}
      <DialogContent
        className="max-h-[90dvh] overflow-y-auto"
        data-testid="create-channel-dialog"
        onCloseAutoFocus={(event) => {
          const trigger = temporaryTrigger?.current;
          if (!trigger?.getClientRects().length) return;
          preserveNewerFocusOnClose(event);
          if (!event.defaultPrevented) {
            event.preventDefault();
            trigger.focus({ preventScroll: true });
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>
            {t(
              lifetime.mode === "normal"
                ? "createChannel.title"
                : "temporary.title",
            )}
          </DialogTitle>
          <DialogDescription>
            {t(
              lifetime.mode === "normal"
                ? "createChannel.description"
                : "temporary.description",
            )}
          </DialogDescription>
        </DialogHeader>

        <Input
          autoFocus
          placeholder={t(
            lifetime.mode === "normal"
              ? "createChannel.namePlaceholder"
              : "temporary.optionalTitle",
          )}
          value={name ?? suggestion}
          onFocus={(event) => {
            if (name === null && suggestion) event.currentTarget.select();
          }}
          onBlur={() => {
            if (suggestion && !name?.trim()) setName(null);
          }}
          onChange={(e) => setName(e.target.value)}
          aria-label={t(
            lifetime.mode === "normal"
              ? "createChannel.namePlaceholder"
              : "temporary.optionalTitle",
          )}
          disabled={busy}
        />

        <TemporaryOptions
          locked={!!closeTemporary}
          value={lifetime}
          onChange={(next) => {
            if (next.mode === "normal") setSuggestion("");
            else if (lifetime.mode === "normal") {
              setSuggestion(suggestTitle());
              if (!name?.trim()) setName(null);
            }
            setLifetime(next);
          }}
          disabled={busy}
        />
        <div className="space-y-1.5">
          <div
            ref={inviteHeading}
            tabIndex={-1}
            className="flex items-center gap-2 text-[12px] font-semibold text-muted-foreground"
          >
            <Users className="h-3.5 w-3.5" />
            {t("createChannel.invite")}
            {selectedCount > 0 && (
              <span role="status" className="text-signal tabular-nums">
                · {selectedCount}
              </span>
            )}
          </div>
          <motion.div
            initial={animatePeers ? "hidden" : false}
            animate="visible"
            variants={listStagger}
            className={peers.length === 0 ? "rounded-lg border p-1" : undefined}
          >
            {!loaded &&
              (loadFailed ? (
                <div role="alert" className="space-y-2 p-2 text-sm">
                  <p>{t("contactVisibility.loadError")}</p>
                  {policyOwner && (
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={() => {
                        inviteHeading.current?.focus();
                        void reloadPolicy(policyOwner);
                      }}
                    >
                      {t("common.retry")}
                    </Button>
                  )}
                </div>
              ) : (
                <p role="status" className="p-2 text-sm">
                  {t("common.loading")}
                </p>
              ))}
            {loaded && peers.length === 0 && (
              <p className="px-2 py-3 text-center text-sm text-muted-foreground">
                {t("createChannel.noPeers")}
              </p>
            )}
            {peers.length > 0 && (
              <VirtualRosterList
                items={peers}
                searchLabel={t("createChannel.invite")}
                searchText={(p) => {
                  const identity = displayIdentity({
                    accountId: p.account_id,
                    deviceId: p.user_id,
                    fallbackName: p.name,
                    accounts,
                    peers: rawPeers,
                    favorites,
                  });
                  return [
                    identity.name,
                    identity.canonicalName,
                    identity.accountId,
                  ].join(" ");
                }}
                maxHeight={224}
                className="space-y-0.5 overflow-y-auto rounded-lg border p-1"
                itemKey={peerAccountKey}
                renderItem={(p) => {
                  const key = peerAccountKey(p);
                  const on = !!selected[key];
                  const identity = displayIdentity({
                    accountId: p.account_id,
                    deviceId: p.user_id,
                    accounts,
                    peers: rawPeers,
                    favorites,
                  });
                  return (
                    <motion.button
                      key={key}
                      variants={fadeSlideUp}
                      onClick={() => toggle(key)}
                      aria-pressed={on}
                      disabled={busy}
                      className={cn(
                        "flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left transition-colors",
                        on ? "bg-signal/10" : "hover:bg-accent/50",
                      )}
                    >
                      <div className="min-w-0 flex-1">
                        <IdentityCrest
                          id={key}
                          avatarId={p.account_id ?? undefined}
                          name={identity.name}
                          variant="compact"
                        />
                        <span className="block text-[11px] text-muted-foreground">
                          {t(
                            `createChannel.peerStatus.${peerCompatibilityStatus(
                              p,
                              p.account_id
                                ? compatibilityByAccount[p.account_id]
                                : undefined,
                            )}`,
                          )}
                        </span>
                      </div>
                      <span
                        className={cn(
                          "flex h-5 w-5 shrink-0 items-center justify-center rounded-md border transition-colors",
                          on
                            ? "border-signal bg-signal text-primary-foreground"
                            : "border-input",
                        )}
                      >
                        {on && <Check className="h-3.5 w-3.5" />}
                      </span>
                    </motion.button>
                  );
                }}
              />
            )}
          </motion.div>
        </div>

        {loaded && missingSelection && (
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p role="alert" className="text-xs text-destructive">
              {t("temporary.unavailable")}
            </p>
            <Button
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => {
                setSelected(Object.fromEntries(ids.map((id) => [id, true])));
                inviteHeading.current?.focus();
              }}
            >
              {t("temporary.removeUnavailable")}
            </Button>
          </div>
        )}
        {createError &&
          (compatibilityIssue ? (
            <CompatibilityNotice
              message={t(
                `createChannel.compatibility.${compatibilityIssue.reason}`,
                { defaultValue: createError },
              )}
              help={t("createChannel.compatibilityHelp")}
              refreshLabel={t("createChannel.refreshContacts")}
              chooseLabel={t("createChannel.chooseDifferentMembers")}
              onRefresh={() => void refreshRoster()}
              onChoose={
                compatibilityIssue.canChooseDifferentMembers
                  ? () => {
                      setSelected({});
                      inviteHeading.current?.focus();
                    }
                  : undefined
              }
            />
          ) : (
            <p
              role="alert"
              data-testid="create-channel-error"
              className="break-words text-xs text-destructive"
            >
              {createError}
            </p>
          ))}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" disabled={busy} onClick={requestClose}>
            {t("common.cancel")}
          </Button>
          <Button
            disabled={
              !title ||
              selectedCount === 0 ||
              missingSelection ||
              busy ||
              temporary === null
            }
            onClick={submit}
          >
            {busy && <Loader2 className="h-4 w-4 animate-spin" />}
            {t("common.create")}
          </Button>
        </div>
        {confirmDiscard && (
          <Dialog open onOpenChange={setConfirmDiscard}>
            <DialogContent aria-describedby={undefined}>
              <DialogHeader>
                <DialogTitle>{t("notes.discardPrompt")}</DialogTitle>
              </DialogHeader>
              <div className="flex flex-wrap justify-end gap-2">
                <Button
                  autoFocus
                  variant="outline"
                  onClick={() => setConfirmDiscard(false)}
                >
                  {t("common.cancel")}
                </Button>
                <Button variant="destructive" onClick={close}>
                  {t("notes.discard")}
                </Button>
              </div>
            </DialogContent>
          </Dialog>
        )}
      </DialogContent>
    </Dialog>
  );
}
