import { AppSelect } from "@/components/ui/app-select";
import { useLayoutEffect, useEffect, useState, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { nearbyApi } from "@/lib/api/nearby";
import { Button } from "@/components/ui/button";
import { captureRuntimeOwner } from "@/store/ownership";
import { errorMessage } from "@/lib/error";
import { ForumBody } from "./ForumBody";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  type ForumImage,
  packForumBody,
  unpackForumBody,
  maxImages,
} from "./forumContent";

type Api = ReturnType<typeof nearbyApi>;
type Version = Awaited<ReturnType<Api["conflicts"]>>[number];

export function NearbyConflictEditor({
  api,
  id,
  initial,
  onReview,
  device,
  baseRevision,
  onRebase,
  disabled,
  drafts,
  onDraftCountChange,
  onResolved,
}: {
  api: Api;
  disabled?: boolean;
  device?: string;
  baseRevision?: number;
  onRebase?: (revision: number) => void;
  onReview?: (value: boolean) => void;
  initial?:
    { text: string; markdown: boolean; images: ForumImage[] } | null | false;
  drafts: Map<
    string,
    { text: string; markdown: boolean; images: ForumImage[] }
  >;
  id: string;
  onDraftCountChange?: (count: number) => void;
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
  const [latest, showLatest] = useState<Awaited<ReturnType<Api["read"]>>>();
  const [versions, setVersions] = useState<Version[]>([]);
  const [selected, select] = useState(0);
  const [images, setImages] = useState<{ head: string; data: string[] } | null>(
    null,
  );
  const [discard, setDiscard] = useState(false);
  const retainedMerge = useRef(drafts.has(id));
  const [chooseDraft, choose] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const discardTrigger = useRef<HTMLButtonElement>(null);
  const replacement = useRef<HTMLButtonElement>(null);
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
    const previousCount = drafts.size;
    drafts.set(id, {
      text,
      markdown,
      images: [...allImages.values()]
        .filter(
          (i) => i.data && text.includes("](mesh-image:" + i.digest + ")"),
        )
        .slice(0, maxImages),
    });
    if (drafts.size !== previousCount) onDraftCountChange?.(drafts.size);
    setReplace(false);
  }
  const [needsRefresh, requireRefresh] = useState(false);
  const [mergeError, reportMerge] = useState("");
  const [status, setStatus] = useState("");
  const [busy, setBusy] = useState(false);
  const version = versions[selected];
  const alternative =
    initial ||
    (version && {
      text: unpackForumBody(version.body, [], version.markdown).text,
      markdown: version.markdown,
    });
  const allImages = new Map(
    versions.flatMap((v) =>
      unpackForumBody(v.body, [], v.markdown).images.map(
        (image) => [image.digest, image] as const,
      ),
    ),
  );
  for (const image of [
    ...(drafts.get(id)?.images ?? []),
    ...(initial ? initial.images : []),
  ])
    if (image.data) allImages.set(image.digest, image);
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
  async function load() {
    if (!drafts.has(id) && drafts.size >= 8) {
      setStatus(t("workspace.mergeLimit"));
      return;
    }
    showLatest(undefined);
    reportMerge("");
    setDiscard(false);
    onReview?.(true);
    setBusy(true);
    setReplace(false);
    const started = visit.current;
    try {
      const heads = await readWithDeadline(() => api.conflicts(id));
      if (started !== visit.current) return;
      if (heads.length < 2 && device && baseRevision && onRebase) {
        const current = await readWithDeadline(() => api.read(device, id));
        if (started !== visit.current) return;
        if (current.revision > baseRevision) {
          setVersions([]);
          showLatest(current);
          setStatus("");
          return;
        }
      }
      requireRefresh(false);
      setVersions(heads.length > 1 ? heads : []);
      onReview?.(heads.length > 1);
      select(0);
      if (
        heads.length > 1 &&
        drafts.has(id) &&
        (initial
          ? initial.text !== drafts.get(id)?.text ||
            initial.markdown !== drafts.get(id)?.markdown
          : retainedMerge.current)
      ) {
        choose(true);
      } else choose(false);
      if (heads.length > 1 && !drafts.has(id)) {
        if (initial) edit(initial.text, initial.markdown);
        else {
          setText("");
          setMarkdown(false);
        }
      }
      setStatus(heads.length > 1 ? "" : t("nearby.noConflict"));
    } catch (e) {
      if (started !== visit.current) return;
      onReview?.(!!version);
      setStatus(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  async function resolve() {
    if (!valid) return;
    reportMerge("");
    const owner = captureRuntimeOwner();
    const started = visit.current;
    const submitted = drafts.get(id);
    setBusy(true);
    try {
      // A head-only merge can reuse reviewed storage. For a mixed merge send
      // the entire ordered manifest, including any missing reviewed bytes.
      let attachments: string[] = [];
      if (candidate.data.some(Boolean)) {
        const used = [...allImages.values()].filter((i) =>
          text.includes("](mesh-image:" + i.digest + ")"),
        );
        const bytes = new Map(used.map((i) => [i.digest, i.data]));
        for (const head of versions) {
          if (
            !unpackForumBody(head.body, [], head.markdown).images.some(
              (i) => bytes.get(i.digest) === "",
            )
          )
            continue;
          const data = await readWithDeadline(() =>
            api.conflictImages(id, head.head),
          );
          if (!owner.current() || started !== visit.current) return;
          for (const i of unpackForumBody(head.body, data, head.markdown)
            .images)
            if (i.data) bytes.set(i.digest, i.data);
        }
        attachments = used.map((i) => bytes.get(i.digest) ?? "");
        if (attachments.some((b) => !b)) throw Error(t("workspace.mergeImage"));
      }
      await api.resolve(
        id,
        versions.map((v) => v.head),
        candidate.body,
        candidate.markdown,
        attachments,
      );
      if (owner.current() && drafts.get(id) === submitted) {
        if (drafts.delete(id)) onDraftCountChange?.(drafts.size);
        onResolved();
      } else if (owner.current()) {
        setStatus(t("common.done"));
        setVersions([]);
        onReview?.(false);
      }
    } catch (e) {
      requireRefresh(/conflict changed|heads changed/i.test(errorMessage(e)));
      reportMerge(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-2 [overflow-wrap:anywhere]">
      <Button
        type="button"
        disabled={busy || disabled}
        variant="ghost"
        ref={trigger}
        onClick={() => void load()}
      >
        {t("nearby.versions")}
      </Button>
      {latest && onRebase && initial && (
        <>
          <h3>
            {t("nearby.recent")} · {latest.revision}
          </h3>
          <ForumBody
            body={latest.body}
            markdown={latest.markdown}
            images={latest.images ?? []}
          />
          <h3>
            {t("nearby.edit")} · {baseRevision}
          </h3>
          <textarea
            readOnly
            aria-label={t("nearby.edit")}
            value={initial.text}
          />
          <Button
            type="button"
            disabled={busy}
            onClick={() => onRebase(latest.revision)}
          >
            {t("nearby.rebase")}
          </Button>
        </>
      )}
      {(version || latest) && onReview && (
        <Button
          type="button"
          disabled={busy}
          onClick={() => {
            setVersions([]);
            showLatest(undefined);
            onReview(false);
          }}
        >
          {t("nearby.edit")}
        </Button>
      )}
      {version &&
        [...allImages.values()]
          .filter(
            (i) => i.data && text.includes("](mesh-image:" + i.digest + ")"),
          )
          .map((i) => (
            <img
              className="size-16 rounded object-cover"
              key={i.digest}
              alt={t("message.image")}
              src={"data:image/jpeg;base64," + i.data}
            />
          ))}
      {missingImage && <p role="alert">{t("workspace.mergeImage")}</p>}
      {mergeError && <p role="alert">{mergeError}</p>}
      {needsRefresh && (
        <Button type="button" disabled={busy} onClick={() => void load()}>
          {t("nearby.refresh")}
        </Button>
      )}
      {status && <p role="status">{status}</p>}
      {!version && !latest && drafts.has(id) && (
        <div>
          <textarea aria-label={t("nearby.mergeText")} value={text} readOnly />
          <Button
            ref={discardTrigger}
            type="button"
            onClick={() => {
              if (!discard) {
                setDiscard(true);
                return;
              }
              setDiscard(false);
              if (drafts.delete(id)) onDraftCountChange?.(drafts.size);
              setText("");
              setMarkdown(false);
            }}
          >
            {t(discard ? "nearby.confirmDraft" : "workspace.discard")}
          </Button>
          {discard && (
            <Button
              type="button"
              autoFocus
              onClick={() => {
                setDiscard(false);
                discardTrigger.current?.focus();
              }}
            >
              {t("common.cancel")}
            </Button>
          )}
        </div>
      )}
      {version && chooseDraft && alternative && (
        <div className="grid gap-2">
          <p>{t("workspace.chooseMerge")}</p>
          <textarea
            autoFocus
            aria-label={t("nearby.edit")}
            readOnly
            value={alternative.text}
          />
          <Button
            ref={replacement}
            type="button"
            onClick={() => {
              if (!replace) {
                setReplace(true);
                return;
              }
              retainedMerge.current = false;
              edit(alternative.text, alternative.markdown);
              choose(false);
            }}
          >
            {t(replace ? "workspace.replace" : "nearby.useVersion")}
          </Button>
          {replace && (
            <Button
              type="button"
              autoFocus
              onClick={() => {
                setReplace(false);
                replacement.current?.focus();
              }}
            >
              {t("common.cancel")}
            </Button>
          )}
          <textarea aria-label={t("nearby.mergeText")} readOnly value={text} />
          <Button
            type="button"
            onClick={() => {
              retainedMerge.current = false;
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
          <AppSelect
            className="min-w-0 max-w-full"
            autoFocus
            aria-label={t("nearby.versions")}
            disabled={busy || replace}
            value={selected}
            onChange={(e) => select(Number(e.target.value))}
          >
            {versions.map((v, i) => (
              <option key={v.head} value={i}>
                {i + 1} ·{" "}
                {unpackForumBody(v.body, [], v.markdown).text.slice(0, 48)} ·{" "}
                {v.head.slice(0, 12)}
              </option>
            ))}
          </AppSelect>
          <ForumBody
            body={version.body}
            markdown={version.markdown}
            images={images?.head === version.head ? images.data : []}
          />
          <Button
            type="button"
            ref={replacement}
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
            <Button
              type="button"
              autoFocus
              onClick={() => {
                setReplace(false);
                replacement.current?.focus();
              }}
            >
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
            aria-label={t("nearby.mergeText")}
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
            disabled={busy || needsRefresh || !valid || replace}
            onClick={() => void resolve()}
          >
            {t("nearby.merge")}
          </Button>
        </>
      )}
    </div>
  );
}
