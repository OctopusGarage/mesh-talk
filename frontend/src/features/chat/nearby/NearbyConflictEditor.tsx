import { useLayoutEffect, useEffect, useState, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { nearbyApi } from "@/lib/api/nearby";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/error";
import { ForumBody } from "./ForumBody";
import { packForumBody, unpackForumBody, maxImages } from "./forumContent";

type Api = ReturnType<typeof nearbyApi>;
type Version = Awaited<ReturnType<Api["conflicts"]>>[number];

export function NearbyConflictEditor({
  api,
  id,
  initial,
  onReview,
  disabled,
  drafts,
  onResolved,
}: {
  api: Api;
  disabled?: boolean;
  onReview?: (value: boolean) => void;
  initial?: { text: string; markdown: boolean } | null | false;
  drafts: Map<string, { text: string; markdown: boolean }>;
  id: string;
  onResolved: () => void;
}) {
  const { t } = useTranslation();
  const visit = useRef(Symbol());
  useEffect(
    () => () => {
      visit.current = Symbol();
    },
    [],
  );
  const [versions, setVersions] = useState<Version[]>([]);
  const [selected, select] = useState(0);
  const [images, setImages] = useState<{ head: string; data: string[] } | null>(
    null,
  );
  const [discard, setDiscard] = useState(false);
  const [chooseDraft, choose] = useState(false);
  const [replace, setReplace] = useState(false);
  useLayoutEffect(() => {
    setDiscard(false);
    setReplace(false);
  }, []);
  const [text, setText] = useState(drafts.get(id)?.text ?? "");
  const [markdown, setMarkdown] = useState(drafts.get(id)?.markdown ?? false);
  function edit(text: string, markdown: boolean) {
    setDiscard(false);
    setText(text);
    setMarkdown(markdown);
    drafts.set(id, { text, markdown });
    setReplace(false);
  }
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const version = versions[selected];
  const allImages = new Map(
    versions.flatMap((v) =>
      unpackForumBody(v.body, [], v.markdown).images.map(
        (image) => [image.digest, image] as const,
      ),
    ),
  );
  const candidate = packForumBody(text, markdown, [...allImages.values()]);
  const missingImage =
    markdown &&
    Array.from(text.matchAll(/\]\(mesh-image:([a-f0-9]{64})\)/gi)).some(
      (match) => !allImages.has(match[1]),
    );
  const valid =
    !missingImage &&
    text.trim() &&
    candidate.data.length <= maxImages &&
    new TextEncoder().encode(candidate.body).length <= 8192;
  useEffect(() => {
    if (
      !version?.markdown ||
      !unpackForumBody(version.body, [], true).images.length
    )
      return;
    let current = true;
    void api
      .conflictImages(id, version.head)
      .then((data) => {
        if (current) setImages({ head: version.head, data });
      })
      .catch((e) => {
        if (current) setStatus(errorMessage(e));
      });
    return () => {
      current = false;
    };
  }, [api, id, version]);
  function adopt(v: Version) {
    setText(unpackForumBody(v.body, [], v.markdown).text);
    setMarkdown(v.markdown);
  }
  async function load() {
    if (!drafts.has(id) && drafts.size >= 8) {
      setStatus(t("workspace.mergeLimit"));
      return;
    }
    setDiscard(false);
    onReview?.(true);
    setBusy(true);
    setReplace(false);
    try {
      const started = visit.current;
      const heads = await api.conflicts(id);
      if (started !== visit.current) {
        onReview?.(!!version);
        return;
      }
      setVersions(heads.length > 1 ? heads : []);
      onReview?.(heads.length > 1);
      select(0);
      if (
        heads.length > 1 &&
        initial &&
        drafts.has(id) &&
        (initial.text !== drafts.get(id)?.text ||
          initial.markdown !== drafts.get(id)?.markdown)
      ) {
        choose(true);
      } else choose(false);
      if (heads.length > 1 && !drafts.has(id)) {
        if (initial) edit(initial.text, initial.markdown);
        else adopt(heads[0]);
      }
      setStatus(heads.length > 1 ? "" : t("nearby.noConflict"));
    } catch (e) {
      onReview?.(!!version);
      setStatus(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  async function resolve() {
    if (!valid) return;
    const started = visit.current;
    const submitted = drafts.get(id);
    setBusy(true);
    try {
      await api.resolve(
        id,
        versions.map((v) => v.head),
        candidate.body,
        candidate.markdown,
      );
      if (started === visit.current && drafts.get(id) === submitted) {
        drafts.delete(id);
        onResolved();
      } else if (started !== visit.current) {
        setStatus(t("common.done"));
        setVersions([]);
        onReview?.(false);
      }
    } catch (e) {
      setStatus(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid gap-2">
      <Button
        type="button"
        disabled={busy || disabled}
        variant="ghost"
        onClick={() => void load()}
      >
        {t("nearby.versions")}
      </Button>
      {version && onReview && (
        <Button
          type="button"
          disabled={busy}
          onClick={() => {
            setVersions([]);
            onReview(false);
          }}
        >
          {t("nearby.edit")}
        </Button>
      )}
      {missingImage && <p role="alert">{t("workspace.mergeImage")}</p>}
      {status && <p role="status">{status}</p>}
      {!version && drafts.has(id) && (
        <div>
          <textarea aria-label={t("nearby.merge")} value={text} readOnly />
          <Button
            type="button"
            onClick={() => {
              if (!discard) {
                setDiscard(true);
                return;
              }
              setDiscard(false);
              drafts.delete(id);
              setText("");
              setMarkdown(false);
            }}
          >
            {t(discard ? "nearby.confirmDraft" : "workspace.discard")}
          </Button>
        </div>
      )}
      {version && chooseDraft && initial && (
        <div className="grid gap-2">
          <p>{t("workspace.chooseMerge")}</p>
          <textarea
            aria-label={t("nearby.edit")}
            readOnly
            value={initial.text}
          />
          <Button
            type="button"
            onClick={() => {
              if (!replace) {
                setReplace(true);
                return;
              }
              edit(initial.text, initial.markdown);
              choose(false);
            }}
          >
            {t(replace ? "workspace.replace" : "nearby.useVersion")}
          </Button>
          <textarea aria-label={t("nearby.merge")} readOnly value={text} />
          <Button
            type="button"
            onClick={() => {
              setReplace(false);
              choose(false);
            }}
          >
            {t("nearby.resume")}
          </Button>
        </div>
      )}
      {version && !chooseDraft && (
        <>
          <select
            aria-label={t("nearby.versions")}
            disabled={busy || replace}
            value={selected}
            onChange={(e) => select(Number(e.target.value))}
          >
            {versions.map((v, i) => (
              <option key={v.head} value={i}>
                {i + 1} · {v.head.slice(0, 12)}
              </option>
            ))}
          </select>
          <ForumBody
            body={version.body}
            markdown={version.markdown}
            images={images?.head === version.head ? images.data : []}
          />
          <Button
            type="button"
            variant="outline"
            disabled={busy}
            onClick={() => {
              if (drafts.has(id) && !replace) {
                setReplace(true);
                return;
              }
              edit(
                unpackForumBody(version.body, [], version.markdown).text,
                version.markdown,
              );
              setReplace(false);
            }}
          >
            {t(replace ? "workspace.replace" : "nearby.useVersion")}
          </Button>
          {replace && (
            <Button type="button" autoFocus onClick={() => setReplace(false)}>
              {t("common.cancel")}
            </Button>
          )}
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              disabled={busy}
              checked={markdown}
              onChange={(e) => edit(text, e.target.checked)}
            />
            Markdown
          </label>
          <textarea
            aria-label={t("nearby.merge")}
            disabled={busy}
            rows={5}
            value={text}
            onChange={(e) => edit(e.target.value, markdown)}
          />
          <small role="status">
            {new TextEncoder().encode(candidate.body).length} / 8192 B ·{" "}
            {candidate.data.length}/{maxImages} · {t("nearby.imageLimit")}
          </small>
          <Button
            type="button"
            disabled={busy || !valid || replace}
            onClick={() => void resolve()}
          >
            {t("nearby.merge")}
          </Button>
        </>
      )}
    </div>
  );
}
