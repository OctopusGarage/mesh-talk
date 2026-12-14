import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { NearbyFavorite, nearbyApi } from "@/lib/api/nearby";
import { ArrowLeft, Bookmark } from "lucide-react";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/error";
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
  const [generation, reload] = useState(0);
  const [items, setItems] = useState<NearbyFavorite[]>([]);
  const [more, setMore] = useState(false);
  const [selected, select] = useState<NearbyFavorite | null>(null);
  const [error, setError] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let active = true;
    api
      .favorites(offset)
      .then(([rows, next]) => {
        if (!active) return;
        if (offset && !rows.length) {
          page(offset - 32);
          return;
        }
        setItems(rows);
        setMore(next);
      })
      .catch((e) => {
        if (active) setError(errorMessage(e));
      });
    return () => {
      active = false;
    };
  }, [api, offset, generation]);
  async function action(item: NearbyFavorite, remove: boolean) {
    setBusy(true);
    setError("");
    try {
      if (remove) {
        await api.removeBookmark(item.post.author, item.post.id);
        select(null);
        reload((v) => v + 1);
      } else {
        const copy = await api.favorite(item.post.author, item.post.id);
        select(copy);
        setNote(copy?.note ?? "");
      }
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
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
    <section className="grid gap-3">
      <Button
        variant="ghost"
        className="justify-self-start"
        disabled={busy}
        onClick={selected ? () => select(null) : onClose}
      >
        <ArrowLeft size={16} />
        {t(selected ? "nearby.saved" : "nearby.back")}
      </Button>
      {error && <p role="alert">{error}</p>}
      {selected ? (
        <>
          <p className="text-xs text-muted-foreground">{t(status(selected))}</p>
          {selected.body != null && (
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
              value={note}
              maxLength={1000}
              onChange={(e) => setNote(e.target.value)}
            />
          </label>
          <Button
            disabled={busy || note === (selected.note ?? "")}
            onClick={async () => {
              setBusy(true);
              try {
                await api.saveNote(
                  selected.post.author,
                  selected.post.id,
                  note,
                );
                select({ ...selected, note });
              } catch (e) {
                setError(errorMessage(e));
              } finally {
                setBusy(false);
              }
            }}
          >
            {t("common.save")}
          </Button>
          <Button
            disabled={busy}
            variant="outline"
            onClick={() => void action(selected, true)}
          >
            {t("nearby.unbookmark")}
          </Button>
        </>
      ) : (
        <>
          {!items.length && (
            <p className="grid justify-items-center gap-3 py-10 text-sm text-muted-foreground">
              <Bookmark size={26} />
              {t("nearby.emptySaved")}
            </p>
          )}
          {items.map((item) => (
            <button
              className="grid min-w-0 gap-1 rounded-md border-b px-2 py-3 text-left hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
              key={item.post.author + item.post.id}
              disabled={busy}
              onClick={() => void action(item, false)}
            >
              <strong className="line-clamp-2 break-words text-sm">
                {item.post.preview || item.post.author}
              </strong>
              <small className="text-muted-foreground">{t(status(item))}</small>
            </button>
          ))}
          {offset > 0 && (
            <Button onClick={() => page(offset - 32)}>
              {t("nearby.previous")}
            </Button>
          )}
          {more && (
            <Button onClick={() => page(offset + 32)}>
              {t("nearby.next")}
            </Button>
          )}
        </>
      )}
    </section>
  );
}
