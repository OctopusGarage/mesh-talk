import { visibleInPane } from "@/lib/chatLayout";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  useLayoutEffect,
  useEffect,
  useState,
  useRef,
  useEffectEvent,
} from "react";
import { useTranslation } from "react-i18next";
import type { NearbyFavorite, nearbyApi } from "@/lib/api/nearby";
import { ArrowLeft, Bookmark } from "lucide-react";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/error";
import { authorName } from "./forumWorkspace";
import { PostSummary } from "./PostSummary";
import { ForumBody } from "./ForumBody";

export function NearbySavedPanel({
  api,
  posts,
  returnToReader,
  onStopped,
  onClose,
}: {
  api: ReturnType<typeof nearbyApi>;
  returnToReader?: boolean;
  onStopped?: (post: NearbyFavorite["post"]) => void;
  posts?: NearbyFavorite["post"][];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [offset, page] = useState(0);
  const requestedPage = useRef(0);
  const confirmedPage = useRef(0);
  const failedPage = useRef<number | null>(null);
  function request(next: number) {
    requestedPage.current = next;
  }
  const [loading, setLoading] = useState(true);
  const [confirm, setConfirm] = useState(false);
  const [discard, setDiscard] = useState(false);
  const back = useRef<HTMLButtonElement>(null);
  const listScroll = useRef(0);
  const origin = useRef("");
  const moving = useRef(false);
  const removedIndex = useRef<number | null>(null);
  const visit = useRef(Symbol());
  useEffect(
    () => () => {
      visit.current = Symbol();
    },
    [],
  );
  const [generation, reload] = useState(0);
  const [items, setItems] = useState<NearbyFavorite[]>([]);
  const [more, setMore] = useState(false);
  const [selected, select] = useState<NearbyFavorite | null>(null);
  const [error, setError] = useState("");
  const [pageError, setPageError] = useState("");
  const [gone, setGone] = useState(false);
  const [failedItem, failed] = useState<NearbyFavorite | null>(null);
  const [changedNote, warnNote] = useState(false);
  const [note, setNote] = useState("");
  const [rechecking, check] = useState(true);
  const [attempt, retry] = useState(0);
  const [unavailable, markUnavailable] = useState(false);
  const [busy, setBusy] = useState(false);
  useLayoutEffect(() => {
    check(true);
    setItems([]);
    setMore(false);
    setLoading(true);
    setConfirm(false);
    setDiscard(false);
    back.current?.focus({ preventScroll: true });
  }, []);
  function reconcile(copy: NearbyFavorite) {
    markUnavailable(false);
    setItems((rows) =>
      rows.map((row) =>
        row.post.id === copy.post.id && row.post.author === copy.post.author
          ? copy.body == null
            ? { ...copy, saved_revision: null }
            : copy
          : row,
      ),
    );
    select(copy);
  }
  const applyResume = useEffectEvent((copy: NearbyFavorite) => {
    if (
      !selected ||
      selected.post.author !== copy.post.author ||
      selected.post.id !== copy.post.id
    )
      return;
    const current = copy.note ?? "";
    const baseline = selected.note ?? "";
    if (note === baseline || note === current) {
      setNote(current);
      warnNote(false);
    } else if (current !== baseline) warnNote(true);
    reconcile(copy);
  });
  const indexed = posts?.find(
    (p) => p.id === selected?.post.id && p.author === selected.post.author,
  );
  const visibleRevision = indexed
    ? [
        indexed.author,
        indexed.id,
        indexed.revision,
        indexed.digest,
        indexed.stale,
        indexed.cached,
        indexed.carry,
      ].join(":")
    : "";
  const lastRevision = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (!selected) {
      lastRevision.current = null;
      return;
    }
    if (busy) return;
    if (lastRevision.current !== visibleRevision) {
      const previous = lastRevision.current;
      lastRevision.current = visibleRevision;
      if (
        previous !== null ||
        (indexed &&
          (indexed.revision !== selected.post.revision ||
            indexed.stale !== selected.post.stale ||
            indexed.cached !== selected.post.cached ||
            indexed.carry !== selected.post.carry ||
            indexed.digest !== selected.post.digest))
      ) {
        setConfirm(false);
        check(true);
        retry((v) => v + 1);
      }
    }
  }, [visibleRevision, selected, busy, indexed]);
  // Invalidate this page only when a listed post changes in the board.
  const rowVersions = items
    .map(({ post }) => {
      const current = posts?.find(
        (p) => p.id === post.id && p.author === post.author,
      );
      return current
        ? [
            current.id,
            current.author,
            current.revision,
            current.digest,
            current.stale,
            current.cached,
            current.carry,
          ].join(":")
        : "";
    })
    .join("|");
  const keys = JSON.stringify(items.map((i) => [i.post.author, i.post.id]));
  const previousRows = useRef({ keys, versions: rowVersions });
  useLayoutEffect(() => {
    if (busy || loading || selected) return;
    const last = previousRows.current;
    previousRows.current = { keys, versions: rowVersions };
    if (last.keys === keys && last.versions !== rowVersions) {
      setLoading(true);
      setItems([]);
      request(offset);
      reload((n) => n + 1);
    }
  }, [keys, rowVersions, busy, loading, selected, offset]);
  const resume = useEffectEvent(async (active: () => boolean) => {
    if (!selected) return;
    check(true);
    const copy = await readWithDeadline(() =>
      api.favorite(selected.post.author, selected.post.id),
    );
    if (!active()) return;
    if (!copy) {
      markUnavailable(true);
      setConfirm(false);
      setError(t("common.loadFailed"));
      return;
    }
    applyResume(copy);
  });
  useEffect(() => {
    let active = true;
    const token = visit.current;
    void resume(() => active && token === visit.current)
      .finally(() => {
        if (active) check(false);
      })
      .catch((e) => {
        if (active && token === visit.current) {
          markUnavailable(true);
          setConfirm(false);
          setError(errorMessage(e));
        }
      });
    return () => {
      active = false;
    };
  }, [api, attempt]);
  useEffect(() => {
    let active = true;
    const requested = requestedPage.current;
    failedPage.current = null;
    setPageError("");
    let redirect = false;
    setBusy(false);
    setLoading(true);
    setGone(false);
    failed(null);
    setError("");
    readWithDeadline(() => api.favorites(requested))
      .then(([rows, next]) => {
        if (!active) return;
        if (requested && !rows.length) {
          redirect = true;
          request(requested - 32);
          reload((n) => n + 1);
          return;
        }
        confirmedPage.current = requested;
        page(requested);
        setItems(rows);
        setMore(next);
      })
      .catch((e) => {
        // Keep the last confirmed page available after a failed page change.
        if (active) {
          failedPage.current = requested;
          request(confirmedPage.current);
          setPageError(errorMessage(e));
        }
      })
      .finally(() => {
        if (active && !redirect) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [api, generation]);
  const selectedId = selected?.post.id;
  useEffect(() => {
    if (selectedId) {
      if (!back.current?.parentElement?.contains(document.activeElement))
        back.current?.focus();
    } else if (!loading && moving.current) {
      moving.current = false;
      const section = back.current?.parentElement;
      if (section?.parentElement) section.parentElement.scrollTop = 0;
      if (
        section &&
        (document.activeElement === document.body ||
          section.contains(document.activeElement))
      ) {
        (
          section.querySelector<HTMLButtonElement>(
            "[data-retry-page],[data-saved-id]",
          ) ?? back.current
        )?.focus();
      }
    } else if (!loading && origin.current) {
      const row = back.current?.parentElement?.querySelector<HTMLButtonElement>(
        '[data-saved-id="' + CSS.escape(origin.current) + '"]',
      );
      const rows =
        back.current?.parentElement?.querySelectorAll<HTMLButtonElement>(
          "[data-saved-id]",
        );
      const neighbor =
        rows && removedIndex.current !== null
          ? rows[Math.min(removedIndex.current, rows.length - 1)]
          : null;
      const pane = back.current?.parentElement?.parentElement;
      if (pane) pane.scrollTop = listScroll.current;
      if (row && pane && !visibleInPane(row, pane))
        row.scrollIntoView?.({ block: "nearest" });
      (row ?? neighbor ?? back.current)?.focus({ preventScroll: !!row });
      removedIndex.current = null;
      origin.current = "";
    }
  }, [selectedId, loading]);
  useLayoutEffect(() => {
    const section = back.current?.parentElement;
    if (
      (failedItem || gone) &&
      !busy &&
      section &&
      (document.activeElement === document.body ||
        section.contains(document.activeElement))
    )
      section.querySelector<HTMLButtonElement>("[data-retry-page]")?.focus();
  }, [failedItem, gone, busy]);
  const authorLabel = (post: NearbyFavorite["post"]) => {
    const name = authorName(post);
    return (
      <span title={post.author}>
        {name}
        {name !== post.author && (
          <span className="sr-only"> ({post.author})</span>
        )}
      </span>
    );
  };
  const dirty = !!selected && note !== (selected.note ?? "");
  function leave() {
    if (busy) return;
    if (confirm || discard) {
      setConfirm(false);
      setDiscard(false);
      back.current?.focus();
      return;
    }
    if (dirty) {
      setDiscard(true);
      return;
    }
    returnToList();
  }
  function returnToList() {
    setError("");
    setGone(false);
    failed(null);
    warnNote(false);
    check(false);
    visit.current = Symbol();
    if (selected) {
      if (unavailable || rechecking) {
        request(offset);
        setItems([]);
        setLoading(true);
        reload((n) => n + 1);
      }
      select(null);
    } else onClose();
  }
  async function action(item: NearbyFavorite, remove: boolean) {
    const token = Symbol();
    visit.current = token;
    setBusy(true);
    setGone(false);
    failed(null);
    setError("");
    try {
      if (remove) {
        const accepted = await api.removeBookmark(
          item.post.author,
          item.post.id,
          item.note ?? "",
          item.saved_revision == null
            ? null
            : [item.saved_revision, item.saved_digest ?? ""],
        );
        if (token !== visit.current) return;
        if (accepted === false) {
          setConfirm(false);
          setError(t("nearby.savedChanged"));
          check(true);
          retry((v) => v + 1);
          return;
        }
        onStopped?.(item.post);
        setConfirm(false);
        removedIndex.current = Math.max(
          0,
          items.findIndex(
            (r) =>
              r.post.author === item.post.author && r.post.id === item.post.id,
          ),
        );
        setLoading(true);
        setItems([]);
        select(null);
        request(offset);
        reload((v) => v + 1);
      } else {
        const copy = await readWithDeadline(() =>
          api.favorite(item.post.author, item.post.id),
        );
        if (token !== visit.current) return;
        if (!copy) {
          setItems((rows) => rows.filter((r) => r !== item));
          setGone(true);
          setError(t("nearby.savedGone"));
          return;
        }
        const pane = back.current?.parentElement?.parentElement;
        listScroll.current = pane?.scrollTop ?? 0;
        if (pane) pane.scrollTop = 0;
        origin.current = item.post.author + ":" + item.post.id;
        warnNote(false);
        reconcile(copy);
        setNote(copy?.note ?? "");
      }
    } catch (e) {
      if (token === visit.current) {
        if (!remove) failed(item);
        setError(errorMessage(e));
      }
    } finally {
      if (token === visit.current) setBusy(false);
    }
  }
  // saved_posts omits bodies by design. Only the individual detail returns one.
  const status = (item: NearbyFavorite, detail = false) =>
    item.withdrawn
      ? "nearby.removedByAuthor"
      : item.saved_revision == null || (detail && item.body == null)
        ? "nearby.pending"
        : item.current === false || item.saved_revision !== item.post.revision
          ? "nearby.stale"
          : "nearby.cached";
  return (
    <section
      data-unsaved-workspace={dirty ? "forum" : undefined}
      className="grid gap-3"
      onKeyDown={(e) => {
        if (
          e.key === "Escape" &&
          !e.defaultPrevented &&
          !e.nativeEvent.isComposing &&
          e.nativeEvent.keyCode !== 229
        ) {
          e.preventDefault();
          e.stopPropagation();
          leave();
        }
      }}
    >
      <Button
        variant="ghost"
        className="sticky top-0 z-10 justify-self-start bg-background"
        disabled={busy}
        autoFocus
        ref={back}
        onClick={leave}
      >
        <ArrowLeft size={16} />
        {t(
          selected
            ? "nearby.saved"
            : returnToReader
              ? "nearby.backToReader"
              : "nearby.back",
        )}
      </Button>
      {error && <p role="alert">{error}</p>}
      {!selected && pageError && <p role="alert">{pageError}</p>}

      {selected ? (
        <>
          <p role="status" className="break-all text-xs text-muted-foreground">
            {authorLabel(selected.post)} ·{" "}
            {t(
              rechecking
                ? "common.loading"
                : unavailable
                  ? "common.loadFailed"
                  : status(selected, true),
            )}
          </p>
          <Button
            disabled={rechecking || busy || confirm || discard}
            onClick={() => {
              setError("");
              check(true);
              retry((v) => v + 1);
            }}
          >
            {t(unavailable ? "common.retry" : "nearby.checkCopy")}
          </Button>
          {!unavailable && selected.post.carry && (
            <Button
              disabled={busy || rechecking}
              onClick={async () => {
                const token = Symbol();
                visit.current = token;
                setBusy(true);
                setError("");
                try {
                  await api.stopSavedCarry(
                    selected.post.author,
                    selected.post.id,
                  );
                  if (token === visit.current) {
                    onStopped?.(selected.post);
                    reconcile({
                      ...selected,
                      post: { ...selected.post, carry: false },
                    });
                  }
                } catch (e) {
                  if (token === visit.current) setError(errorMessage(e));
                } finally {
                  if (token === visit.current) setBusy(false);
                }
              }}
            >
              {t("workspace.stop")}
            </Button>
          )}
          {!rechecking && !unavailable && selected.body != null && (
            <ForumBody
              body={selected.body}
              markdown={selected.markdown}
              images={selected.images ?? []}
            />
          )}
          {changedNote && dirty && !unavailable && !rechecking && (
            <div role="alert" className="grid gap-2 rounded-md border p-3">
              <p>{t("nearby.changedNote")}</p>
              <p className="select-text whitespace-pre-wrap break-words">
                {selected.note || "—"}
              </p>
              <Button
                type="button"
                variant="outline"
                className="justify-self-start"
                onClick={() => warnNote(false)}
              >
                {t("nearby.reviewedNote")}
              </Button>
            </div>
          )}
          {((!unavailable && !rechecking) || dirty) && (
            <label className="grid gap-1 text-sm">
              {t("nearby.note")}
              {dirty && (
                <span role="status" className="text-xs text-muted-foreground">
                  {t("nearby.unsaved")}
                </span>
              )}
              <textarea
                className="rounded-md border bg-background p-2 text-sm"
                readOnly={unavailable || rechecking}
                disabled={busy || confirm || discard}
                value={note}
                maxLength={1000}
                onChange={(e) => {
                  if (e.target.value === (selected.note ?? "")) warnNote(false);
                  setNote(e.target.value);
                }}
              />
            </label>
          )}
          <Button
            className="justify-self-start"
            disabled={
              changedNote ||
              rechecking ||
              unavailable ||
              busy ||
              !dirty ||
              discard
            }
            onClick={async () => {
              const token = Symbol();
              visit.current = token;
              setBusy(true);
              setError("");
              try {
                const accepted = await api.saveNote(
                  selected.post.author,
                  selected.post.id,
                  note,
                  selected.note ?? "",
                );
                if (token !== visit.current) return;
                if (accepted === false) {
                  check(true);
                  retry((v) => v + 1);
                } else reconcile({ ...selected, note });
              } catch (e) {
                if (token === visit.current) setError(errorMessage(e));
              } finally {
                if (token === visit.current) setBusy(false);
              }
            }}
          >
            {t("common.save")}
          </Button>
          {confirm || discard ? (
            <div className="grid gap-2">
              <p role="alert">
                {t(discard ? "workspace.discard" : "workspace.remove")}
              </p>
              <Button
                autoFocus
                disabled={busy}
                onClick={() => {
                  setConfirm(false);
                  setDiscard(false);
                  back.current?.focus();
                }}
              >
                {t("common.cancel")}
              </Button>
              <Button
                disabled={
                  busy || (!discard && (rechecking || unavailable || dirty))
                }
                variant="destructive"
                onClick={() => {
                  if (discard) {
                    setDiscard(false);
                    returnToList();
                  } else void action(selected, true);
                }}
              >
                {t(discard ? "workspace.discard" : "common.remove")}
              </Button>
            </div>
          ) : (
            <Button
              disabled={rechecking || unavailable || busy || dirty}
              className="justify-self-start text-muted-foreground"
              variant="ghost"
              onClick={() => setConfirm(true)}
            >
              {t("nearby.unbookmark")}
            </Button>
          )}
        </>
      ) : (
        <>
          {loading ? (
            <p role="status">{t("common.loading")}</p>
          ) : error || pageError ? (
            <Button
              data-retry-page=""
              disabled={busy}
              onClick={() => {
                if (failedItem) return void action(failedItem, false);
                moving.current = true;
                request(failedPage.current ?? offset);
                reload((n) => n + 1);
              }}
            >
              {t(gone ? "nearby.refresh" : "common.retry")}
            </Button>
          ) : (
            !items.length && (
              <p className="grid justify-items-center gap-3 py-10 text-sm text-muted-foreground">
                <Bookmark size={26} />
                {t("nearby.emptySaved")}
              </p>
            )
          )}
          {!loading &&
            items.map((item) => (
              <button
                className="grid min-w-0 gap-1 rounded-md border-b px-2 py-3 text-left hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                data-saved-id={item.post.author + ":" + item.post.id}
                key={item.post.author + item.post.id}
                disabled={busy}
                onClick={() => void action(item, false)}
              >
                <PostSummary preview={item.post.preview} />
                <small className="break-all text-muted-foreground">
                  {authorLabel(item.post)} · {t(status(item))}
                  {item.post.carry && (
                    <>
                      {" "}
                      ·{" "}
                      {t(
                        item.post.owned ? "nearby.mayRelay" : "nearby.helping",
                      )}
                    </>
                  )}
                </small>
              </button>
            ))}
          {offset > 0 && (
            <Button
              disabled={busy || loading}
              onClick={() => {
                moving.current = true;
                request(offset - 32);
                reload((n) => n + 1);
              }}
            >
              {t("nearby.previous")}
            </Button>
          )}
          {more && (
            <Button
              disabled={busy || loading}
              onClick={() => {
                moving.current = true;
                request(offset + 32);
                reload((n) => n + 1);
              }}
            >
              {t("nearby.next")}
            </Button>
          )}
        </>
      )}
    </section>
  );
}
