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
import { PostSummary } from "./PostSummary";
import { ForumBody } from "./ForumBody";

export function NearbySavedPanel({
  api,
  onClose,
}: {
  api: ReturnType<typeof nearbyApi>;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [offset, page] = useState(0);
  const [requested, request] = useState(0);
  const [loading, setLoading] = useState(true);
  const [confirm, setConfirm] = useState(false);
  const [discard, setDiscard] = useState(false);
  const back = useRef<HTMLButtonElement>(null);
  const origin = useRef("");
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
  const [note, setNote] = useState("");
  const [rechecking, check] = useState(false);
  const [attempt, retry] = useState(0);
  const [unavailable, markUnavailable] = useState(false);
  const [busy, setBusy] = useState(false);
  useLayoutEffect(() => {
    setConfirm(false);
    setDiscard(false);
  }, []);
  function reconcile(copy: NearbyFavorite) {
    markUnavailable(false);
    setItems((rows) =>
      rows.map((row) =>
        row.post.id === copy.post.id && row.post.author === copy.post.author
          ? copy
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
    if (note === (selected.note ?? "")) setNote(copy.note ?? "");
    reconcile(copy);
  });
  const resume = useEffectEvent(async (active: () => boolean) => {
    if (!selected) return;
    check(true);
    const copy = await api.favorite(selected.post.author, selected.post.id);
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
    check(false);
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
    setBusy(false);
    setLoading(true);
    setError("");
    api
      .favorites(requested)
      .then(([rows, next]) => {
        if (!active) return;
        if (requested && !rows.length) {
          request(requested - 32);
          return;
        }
        page(requested);
        setItems(rows);
        setMore(next);
      })
      .catch((e) => {
        if (active) {
          setError(errorMessage(e));
          setItems([]);
          setMore(false);
        }
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [api, requested, generation]);
  const selectedId = selected?.post.id;
  useEffect(() => {
    if (selectedId) {
      if (!back.current?.parentElement?.contains(document.activeElement))
        back.current?.focus();
    } else if (!loading && origin.current) {
      const row = back.current?.parentElement?.querySelector<HTMLButtonElement>(
        '[data-saved-id="' + CSS.escape(origin.current) + '"]',
      );
      (row ?? back.current)?.focus();
      origin.current = "";
    }
  }, [selectedId, loading]);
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
    check(false);
    visit.current = Symbol();
    if (selected) select(null);
    else onClose();
  }
  async function action(item: NearbyFavorite, remove: boolean) {
    const token = Symbol();
    visit.current = token;
    setBusy(true);
    setError("");
    try {
      if (remove) {
        await api.removeBookmark(item.post.author, item.post.id);
        if (token !== visit.current) return;
        setConfirm(false);
        setItems([]);
        select(null);
        reload((v) => v + 1);
      } else {
        const copy = await api.favorite(item.post.author, item.post.id);
        if (token !== visit.current) return;
        if (!copy) {
          setItems((rows) => rows.filter((r) => r !== item));
          setError(t("common.loadFailed"));
          return;
        }
        origin.current = item.post.author + ":" + item.post.id;
        reconcile(copy);
        setNote(copy?.note ?? "");
      }
    } catch (e) {
      if (token === visit.current) setError(errorMessage(e));
    } finally {
      if (token === visit.current) setBusy(false);
    }
  }
  const status = (item: NearbyFavorite) =>
    item.withdrawn
      ? "nearby.removedByAuthor"
      : item.saved_revision === null
        ? "nearby.pending"
        : item.current === false || item.saved_revision !== item.post.revision
          ? "nearby.stale"
          : "nearby.cached";
  return (
    <section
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
        className="justify-self-start"
        disabled={busy}
        autoFocus
        ref={back}
        onClick={leave}
      >
        <ArrowLeft size={16} />
        {t(selected ? "nearby.saved" : "nearby.back")}
      </Button>
      {error && <p role="alert">{error}</p>}
      {rechecking && <p role="status">{t("common.loading")}</p>}
      {selected ? (
        <>
          <p className="break-all text-xs text-muted-foreground">
            {selected.post.author} ·{" "}
            {t(unavailable ? "common.loadFailed" : status(selected))}
          </p>
          {unavailable && (
            <Button
              disabled={rechecking}
              onClick={() => {
                setError("");
                retry((v) => v + 1);
              }}
            >
              {t("common.retry")}
            </Button>
          )}{" "}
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
                  if (token === visit.current)
                    select({
                      ...selected,
                      post: { ...selected.post, carry: false },
                    });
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
          <label className="grid gap-1">
            {t("nearby.note")}
            <textarea
              className="rounded-md border bg-background p-2 text-sm"
              readOnly={unavailable}
              disabled={busy || confirm || discard}
              value={note}
              maxLength={1000}
              onChange={(e) => setNote(e.target.value)}
            />
          </label>
          <Button
            disabled={rechecking || unavailable || busy || !dirty || discard}
            onClick={async () => {
              const token = Symbol();
              visit.current = token;
              setBusy(true);
              setError("");
              try {
                await api.saveNote(
                  selected.post.author,
                  selected.post.id,
                  note,
                );
                if (token === visit.current) reconcile({ ...selected, note });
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
                disabled={busy}
                variant="destructive"
                onClick={() => {
                  if (discard) {
                    setDiscard(false);
                    visit.current = Symbol();
                    select(null);
                  } else void action(selected, true);
                }}
              >
                {t(discard ? "workspace.discard" : "common.remove")}
              </Button>
            </div>
          ) : (
            <Button
              disabled={rechecking || unavailable || busy || dirty}
              variant="outline"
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
          ) : error ? (
            <Button onClick={() => reload((n) => n + 1)}>
              {t("common.retry")}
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
                  {item.post.author} · {t(status(item))}
                </small>
              </button>
            ))}
          {offset > 0 && (
            <Button
              disabled={busy || loading}
              onClick={() => request(offset - 32)}
            >
              {t("nearby.previous")}
            </Button>
          )}
          {more && (
            <Button
              disabled={busy || loading}
              onClick={() => request(offset + 32)}
            >
              {t("nearby.next")}
            </Button>
          )}
        </>
      )}
    </section>
  );
}
