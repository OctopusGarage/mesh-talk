import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { shortId } from "@/lib/format";
import type { ManagedEntry, RelayCursor } from "@/lib/api/nearby";
import { useLocalPage, type DiscussionReader } from "./useDiscussion";

type Props = Pick<DiscussionReader, "api" | "current"> & {
  sharingOff: boolean;
  disabled: boolean;
};

export function RelayManager(props: Props) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <div className="grid min-w-0 gap-2 border-y py-2">
      <Button
        size="sm"
        variant="outline"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {t("discussion.manage")}
      </Button>
      {open && <LocalChoices {...props} />}
    </div>
  );
}

function LocalChoices({ api, current, sharingOff, disabled }: Props) {
  const { t } = useTranslation();
  const query = useRef<{ controls: boolean; after: RelayCursor | null }>({
    controls: false,
    after: null,
  });
  const [position, setPosition] = useState<{
    controls: boolean;
    after: RelayCursor | null;
  }>({ controls: false, after: null });
  const load = useCallback(
    () => api.relayPage(query.current.controls, query.current.after),
    [api],
  );
  const { page, busy, setBusy, failed, reader, writer } = useLocalPage(
    api,
    current,
    load,
  );
  const [feedback, setFeedback] = useState("");
  const locked = busy || disabled;
  const { controls, after } = position;

  function move(controls: boolean, after: RelayCursor | null) {
    query.current = { controls, after };
    setPosition(query.current);
    setFeedback("");
    reader.current?.reload(true);
  }

  async function change(row?: ManagedEntry, forget = false) {
    if (!page || writer.current || !reader.current?.live()) return;
    writer.current = true;
    setBusy(true);
    setFeedback("");
    try {
      if (row) {
        await api.stopRelay(row, page.generation, forget);
      } else {
        const result = await api.trimComments();
        if (reader.current?.live())
          setFeedback(t("discussion.trimmed", { total: result.removed }));
      }
    } catch {
      if (reader.current?.live()) setFeedback(t("discussion.failed"));
    } finally {
      writer.current = false;
      if (current()) api.invalidateDiscussion();
    }
  }
  const last = page?.entries[page.entries.length - 1];
  return (
    <section
      className="grid min-w-0 gap-2 text-sm [overflow-wrap:anywhere]"
      aria-label={t("discussion.manage")}
    >
      <div className="flex flex-wrap gap-1">
        {[false, true].map((tab) => (
          <Button
            key={String(tab)}
            size="sm"
            variant={tab === controls ? "secondary" : "ghost"}
            disabled={locked}
            aria-pressed={tab === controls}
            onClick={() => move(tab, null)}
          >
            {t(tab ? "discussion.permissions" : "discussion.pins")}
          </Button>
        ))}
      </div>
      {feedback && <p role="status">{feedback}</p>}
      {failed ? (
        <div role="alert">
          {t("common.loadFailed")}{" "}
          <Button
            size="sm"
            variant="ghost"
            onClick={() => move(controls, after)}
          >
            {t("common.retry")}
          </Button>
        </div>
      ) : !page ? (
        <p role="status">{t("common.loading")}</p>
      ) : !page.entries.length ? (
        <p>{t("discussion.none")}</p>
      ) : (
        <ul className="divide-y">
          {page.entries.map((row) => (
            <li
              key={row.grant + row.target}
              className="grid min-w-0 gap-1 py-2"
            >
              <code className="text-xs text-muted-foreground" title={row.grant}>
                {shortId(row.grant, 12)}
                {row.target && " / " + shortId(row.target, 12)}
              </code>
              {row.target ? (
                <>
                  <bdi>
                    {row.removed
                      ? t("discussion.proof")
                      : (row.preview ?? t("discussion.hidden"))}
                  </bdi>
                  <span className="text-xs">
                    {t(
                      !row.relay
                        ? "discussion.private"
                        : row.paused || sharingOff
                          ? "discussion.suspended"
                          : "discussion.relaying",
                    )}
                  </span>
                  <div className="flex flex-wrap gap-2">
                    {row.relay && (
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={locked}
                        onClick={() => void change(row)}
                      >
                        {t("discussion.stopRelay")}
                      </Button>
                    )}
                    {!row.removed && (
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={locked}
                        onClick={() => void change(row, true)}
                      >
                        {t(
                          row.relay
                            ? "discussion.stopForget"
                            : "discussion.forget",
                        )}
                      </Button>
                    )}
                  </div>
                </>
              ) : (
                <>
                  {row.participate && (
                    <span>{t("discussion.participate")}</span>
                  )}
                  {row.advertise && <span>{t("discussion.advertise")}</span>}
                  {(row.paused || sharingOff) && (
                    <span>{t("discussion.suspended")}</span>
                  )}
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={locked}
                    onClick={() => void change(row)}
                  >
                    {t("discussion.revoke")}
                  </Button>
                </>
              )}
            </li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap gap-1">
        {after && (
          <Button
            size="sm"
            variant="ghost"
            disabled={locked}
            onClick={() => move(controls, null)}
          >
            {t("discussion.first")}
          </Button>
        )}
        {page?.more && last && (
          <Button
            size="sm"
            variant="outline"
            disabled={locked}
            onClick={() => move(controls, [last.grant, last.target])}
          >
            {t("nearby.next")}
          </Button>
        )}
      </div>
      <Button
        className="h-auto whitespace-normal"
        size="sm"
        variant="outline"
        disabled={!page || locked}
        onClick={() => void change()}
      >
        {t("discussion.trim")}
      </Button>
    </section>
  );
}
