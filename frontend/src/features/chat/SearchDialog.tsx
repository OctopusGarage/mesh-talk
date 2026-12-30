import type { PeerInfo } from "@/lib/types";
import { formatShortcut } from "@/lib/screenshotShortcuts";
import { isFindShortcut, looksLikeMac } from "@/lib/platform";
import { preserveNewerFocusOnClose } from "@/components/ui/focus-restoration";
import { isTemporaryId } from "./temporaryLifetime";
import {
  concealmentKey,
  useConcealmentLookup,
} from "@/store/messageConcealment";
import { useSettings } from "@/store/settings";
import { visibleUntil } from "@/store/chatExpiry";
import { useFavoriteClock } from "./favorites/useFavoriteClock";
import { HighlightedText } from "./HighlightedText";
import { useEffect, useMemo, useRef, useState } from "react";
import { Hash, Search, SearchX } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { IdentityGlyph } from "@/components/identity";
import { chat } from "@/lib/api";
import { formatDay } from "@/lib/format";
import { useChat, type Conversation } from "@/store/chat";
import type { ReferencedSearchHit, RecentSearch } from "@/lib/api/chat";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAuth } from "@/store/auth";
import {
  fromHistoryItem,
  sameSearchReference,
} from "@/store/conversationState";
import { useContactPolicy } from "@/store/contactPolicy";
import { visibleSearchHits } from "@/lib/contactVisibility";
import { rosterProjection } from "@/lib/rosterProjection";

const NO_PEERS: PeerInfo[] = [];

function searchTarget(
  hit: ReferencedSearchHit,
  roster: ReturnType<typeof rosterProjection>,
) {
  return hit.reference.kind === "legacy-device"
    ? (hit.account_id ?? roster.accountForDevice(hit.reference.target))
    : hit.reference.target;
}

export function SearchDialog() {
  const { t } = useTranslation();
  const open = useChat((s) => s.open);
  const [dialogOpen, setDialogOpen] = useState(false);
  const peers = useChat((s) => (dialogOpen ? s.peers : NO_PEERS));
  const channels = useChat((s) => s.channels);
  const roster = useMemo(() => rosterProjection(peers), [peers]);
  const ready = useChat((s) => s.ready);
  const runEpoch = useChat((s) => s.runEpoch);
  const identityEpoch = useChat((s) => s.identityEpoch);
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const [query, setQuery] = useState("");
  const returnTo = useRef<HTMLElement | null>(null);
  const mac = looksLikeMac();
  useEffect(() => {
    if (!ready || dialogOpen) return;
    const find = (event: KeyboardEvent) => {
      if (!isFindShortcut(event) || event.repeat) return;
      if (
        document.querySelector(
          '[role="dialog"], [role="alertdialog"], [role="menu"], [data-radix-popper-content-wrapper], [data-shortcut-recording]',
        )
      )
        return;
      event.preventDefault();
      const active = document.activeElement;
      returnTo.current =
        active instanceof HTMLElement && active !== document.body
          ? active
          : null;
      setDialogOpen(true);
    };
    window.addEventListener("keydown", find);
    return () => window.removeEventListener("keydown", find);
  }, [ready, dialogOpen]);
  const [results, setHits] = useState<ReferencedSearchHit[]>([]);
  const local = useSettings((state) => state.local);
  const deadlines = useMemo(
    () =>
      results.map((hit) =>
        visibleUntil(
          { wallClock: hit.wall_clock, expiresAtMs: hit.expires_at_ms },
          local,
        ),
      ),
    [results, local],
  );
  const clock = useFavoriteClock(
    dialogOpen ? deadlines : [],
    false,
    () => dialogOpen,
  );
  const liveResults = useMemo(() => {
    // Exit can still render the portal after the roster subscription ends.
    if (!dialogOpen) return [];
    const visible = new Set(channels?.map((c) => c.channel_id));
    return results.filter(
      (hit, i) =>
        deadlines[i] > clock &&
        (hit.reference.kind !== "channel" ||
          !isTemporaryId(hit.reference.target) ||
          visible.has(hit.reference.target)),
    );
  }, [dialogOpen, results, deadlines, clock, channels]);
  const contacts = useContactPolicy((s) => s.contacts);
  const policyLoaded = useContactPolicy((s) => s.loaded);
  const isConcealed = useConcealmentLookup();
  const hits = useMemo(
    () =>
      visibleSearchHits(liveResults, peers, contacts, policyLoaded).filter(
        (hit) => {
          const r = hit.reference;
          const target = searchTarget(hit, roster);
          const kind = r.kind === "channel" ? "channel" : "account";
          return !isConcealed(
            concealmentKey(owner, kind + ":" + target, r.message_id),
          );
        },
      ),
    [liveResults, contacts, peers, policyLoaded, isConcealed, owner, roster],
  );
  const [coverage, setCoverage] = useState<RecentSearch["coverage"] | null>(
    null,
  );
  const [contextError, setContextError] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  const navigation = useRef(0);
  const visibleHits = useRef(hits);
  visibleHits.current = hits;
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState(false);
  const [retryTick, setRetryTick] = useState(0);
  const [activeIdx, setActiveIdx] = useState(0);
  const selectedIdx = Math.min(activeIdx, Math.max(0, hits.length - 1));
  const searchInFlight = useRef(false);
  const pendingSearch = useRef<(() => Promise<void>) | null>(null);
  const resultsScroll = useRef<HTMLDivElement>(null);
  const resultRefs = useRef<(HTMLButtonElement | null)[]>([]);

  useEffect(() => {
    if (searching || searchError) return;
    const container = resultsScroll.current;
    const result = resultRefs.current[selectedIdx];
    if (!container || !result) return;
    const containerRect = container.getBoundingClientRect();
    const resultRect = result.getBoundingClientRect();
    if (resultRect.top < containerRect.top) {
      container.scrollTop += resultRect.top - containerRect.top;
    } else if (resultRect.bottom > containerRect.bottom) {
      container.scrollTop += resultRect.bottom - containerRect.bottom;
    }
  }, [selectedIdx, hits, searching, searchError]);

  useEffect(() => {
    // Don't invoke backend search before the node is up (gates the one node-dependent
    // control reachable during the two-phase startup window).
    setHits([]);
    setCoverage(null);
    setContextError(null);
    setOpening(false);
    navigation.current++;
    const lease = captureRuntimeOwner();
    if (!dialogOpen || !ready || !lease.current()) {
      setSearching(false);
      setSearchError(dialogOpen);
      return;
    }
    if (!query.trim()) {
      setHits([]);
      setSearching(false);
      setSearchError(false);
      return;
    }
    setSearching(true);
    setSearchError(false);
    // The native scan retains admission until it settles. While it runs,
    // only the latest debounced query from the current dialog may wait.
    let active = true;
    const runSearch = async () => {
      if (!active || !lease.current()) return;
      if (searchInFlight.current) {
        pendingSearch.current = runSearch;
        return;
      }
      searchInFlight.current = true;
      try {
        const results = await chat.searchRecent(lease.owner!, query.trim());
        if (active && lease.current()) {
          setHits(results.hits);
          setCoverage(results.coverage);
          setActiveIdx(0);
        }
      } catch {
        if (active && lease.current()) {
          setHits([]);
          setSearchError(true);
        }
      } finally {
        if (active && lease.current()) setSearching(false);
        searchInFlight.current = false;
        const next = pendingSearch.current;
        pendingSearch.current = null;
        void next?.();
      }
    };
    const debounce = setTimeout(runSearch, 250);
    return () => {
      active = false;
      clearTimeout(debounce);
      if (pendingSearch.current === runSearch) pendingSearch.current = null;
    };
  }, [
    query,
    dialogOpen,
    ready,
    retryTick,
    owner,
    generation,
    runEpoch,
    identityEpoch,
  ]);

  const go = async (h: ReferencedSearchHit) => {
    if (opening || !visibleHits.current.includes(h)) return;
    const lease = captureRuntimeOwner();
    if (!lease.current()) return;
    const request = ++navigation.current;
    const reference = h.reference;
    const account = searchTarget(h, roster);
    if (!account) {
      setContextError("search.legacyUnavailable");
      return;
    }
    const conv: Conversation = {
      kind: reference.kind === "channel" ? "channel" : "account",
      id: account,
      name: h.label,
    };
    setOpening(true);
    setContextError(null);
    try {
      const context = await chat.searchContext(lease.owner!, reference);
      if (
        !lease.current() ||
        request !== navigation.current ||
        !visibleHits.current.includes(h)
      )
        return;
      if (
        context.status !== "found" ||
        !sameSearchReference(reference, context.reference) ||
        reference.message_id === null ||
        !context.messages.some(
          (row) =>
            row.id === reference.message_id &&
            !row.recalled &&
            (row.expires_at_ms == null || row.expires_at_ms > Date.now()),
        )
      ) {
        setContextError("search.contextUnavailable");
        return;
      }
      returnTo.current = null;
      void open(conv, {
        reference,
        context: context.messages.map(fromHistoryItem),
      });
      setDialogOpen(false);
    } catch {
      if (lease.current() && request === navigation.current)
        setContextError("search.contextUnavailable");
    } finally {
      if (lease.current() && request === navigation.current) setOpening(false);
    }
  };

  // Keyboard navigation across results (↑/↓ move, Enter opens).
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
    if (searching || opening || searchError || hits.length === 0) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActiveIdx(Math.min(selectedIdx + 1, hits.length - 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActiveIdx(Math.max(selectedIdx - 1, 0));
    } else if (e.key === "Enter") {
      e.preventDefault();
      const h = hits[selectedIdx];
      if (h) void go(h);
    }
  };

  return (
    <Dialog
      open={dialogOpen}
      onOpenChange={(next) => {
        setDialogOpen(next);
        if (!next) {
          setSearching(false);
          navigation.current++;
        }
      }}
    >
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          data-testid="sidebar-action-search"
          aria-keyshortcuts={mac ? "Meta+f" : "Control+f"}
          aria-label={t("search.title")}
          disabled={!ready}
          className="sidebar-search h-9 w-full min-w-0 justify-start gap-2 rounded-md border border-input bg-background/45 px-2.5 text-[12px] font-normal text-muted-foreground hover:border-ring/40 hover:bg-background/70 hover:text-foreground"
        >
          <Search className="h-4 w-4 shrink-0" />
          <span className="truncate">{t("search.title")}</span>
          <kbd
            aria-hidden="true"
            data-shortcut={formatShortcut("CommandOrControl+KeyF", mac)}
            className="ms-auto shrink-0 rounded border border-border/80 bg-background/60 px-1.5 py-0.5 font-sans text-[11px] before:content-[attr(data-shortcut)] [@media(hover:none)]:hidden"
          />
        </Button>
      </DialogTrigger>
      <DialogContent
        frame="list"
        className="flex flex-col overflow-clip"
        data-testid="search-dialog"
        onCloseAutoFocus={(event) => {
          const previous = returnTo.current;
          returnTo.current = null;
          if (!previous?.isConnected) return;
          preserveNewerFocusOnClose(event);
          if (event.defaultPrevented) return;
          previous.focus({ preventScroll: true });
          if (document.activeElement === previous) event.preventDefault();
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("search.title")}</DialogTitle>
        </DialogHeader>
        <div className="relative">
          <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            autoFocus
            data-testid="search-input"
            type="search"
            autoComplete="off"
            spellCheck={false}
            aria-autocomplete="list"
            placeholder={t("search.placeholder")}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setSearching(ready && !!e.target.value.trim());
              setHits([]);
              setActiveIdx(0);
              setSearchError(!ready);
            }}
            onKeyDown={onKeyDown}
            className="pl-9"
            aria-label={t("search.title")}
            role="combobox"
            aria-controls="search-results"
            aria-expanded={!searching && !searchError && hits.length > 0}
            aria-activedescendant={
              !searching && !searchError && hits.length > 0
                ? `search-result-${selectedIdx}`
                : undefined
            }
          />
        </div>
        {coverage && !searching && (
          <p role="status" className="text-xs text-muted-foreground">
            {t("search.recentCoverage", {
              count: coverage.per_conversation_limit,
            })}
            {coverage.truncated && <> {t("search.truncated")}</>}
          </p>
        )}
        {contextError && (
          <p role="alert" className="text-sm text-muted-foreground">
            {t(contextError)}
          </p>
        )}
        <div
          ref={resultsScroll}
          tabIndex={-1}
          className="min-h-0 flex-1 space-y-1 overflow-y-auto"
        >
          {searching && (
            <p
              role="status"
              className="py-8 text-center text-sm text-muted-foreground"
            >
              {t("search.searching")}
            </p>
          )}
          {!searching && searchError && (
            <div
              role="alert"
              className="flex flex-col items-center gap-2 py-8 text-center text-sm text-muted-foreground"
            >
              <p>{t("search.failed")}</p>
              <Button
                variant="outline"
                size="sm"
                disabled={!ready}
                onClick={() => setRetryTick((n) => n + 1)}
              >
                {t("common.retry")}
              </Button>
            </div>
          )}
          {!searching && !searchError && query.trim() && hits.length === 0 && (
            <div className="flex flex-col items-center gap-2 py-8 text-center">
              <SearchX className="h-7 w-7 text-muted-foreground/60" />
              <p role="status" className="text-sm text-muted-foreground">
                {t("search.noMatches")}
              </p>
            </div>
          )}
          {!searching && !searchError && !query.trim() && (
            <div className="flex flex-col items-center gap-2 py-8 text-center">
              <Search className="h-7 w-7 text-muted-foreground/40" />
              <p className="text-sm text-muted-foreground">
                {t("search.empty")}
              </p>
            </div>
          )}
          <div
            id="search-results"
            aria-busy={searching || opening}
            role="listbox"
            aria-label={t("search.title")}
          >
            {!searching &&
              !searchError &&
              hits.map((h, i) => (
                <button
                  key={i}
                  ref={(node) => {
                    resultRefs.current[i] = node;
                  }}
                  id={`search-result-${i}`}
                  role="option"
                  tabIndex={-1}
                  data-testid="search-result"
                  disabled={opening}
                  onClick={() => void go(h)}
                  onMouseEnter={() => setActiveIdx(i)}
                  aria-selected={i === selectedIdx}
                  className={
                    "flex w-full items-start gap-3 rounded-lg px-2.5 py-2 text-left transition-colors " +
                    (i === selectedIdx ? "bg-accent" : "hover:bg-accent/50")
                  }
                >
                  {h.is_channel ? (
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-[28%] border border-border bg-secondary text-muted-foreground">
                      <Hash className="h-4 w-4" />
                    </div>
                  ) : (
                    <IdentityGlyph
                      seed={h.target}
                      size={36}
                      className="shrink-0"
                    />
                  )}
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate font-display text-sm font-semibold tracking-tight">
                        {h.is_channel ? "#" : ""}
                        {h.label}
                      </span>
                      <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
                        {formatDay(h.wall_clock)}
                      </span>
                    </div>
                    <div className="flex min-w-0 items-baseline gap-1 text-sm text-muted-foreground">
                      <span className="max-w-[30%] shrink-0 truncate text-foreground/70">
                        {h.from_me ? t("common.you") : h.who}:
                      </span>
                      <span className="min-w-0 flex-1 truncate">
                        <HighlightedText text={h.text} term={query} preview />
                      </span>
                    </div>
                  </div>
                </button>
              ))}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
