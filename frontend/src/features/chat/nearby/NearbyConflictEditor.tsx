import { useEffect, useState } from "react";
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
  onResolved,
}: {
  api: Api;
  id: string;
  onResolved: () => void;
}) {
  const { t } = useTranslation();
  const [versions, setVersions] = useState<Version[]>([]);
  const [selected, select] = useState(0);
  const [images, setImages] = useState<{ head: string; data: string[] } | null>(
    null,
  );
  const [text, setText] = useState("");
  const [markdown, setMarkdown] = useState(false);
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
  const valid =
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
    setBusy(true);
    try {
      const heads = await api.conflicts(id);
      setVersions(heads.length > 1 ? heads : []);
      select(0);
      if (heads.length) adopt(heads[0]);
      setStatus(heads.length > 1 ? "" : t("nearby.noConflict"));
    } catch (e) {
      setStatus(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  async function resolve() {
    if (!valid) return;
    setBusy(true);
    try {
      await api.resolve(
        id,
        versions.map((v) => v.head),
        candidate.body,
        candidate.markdown,
      );
      onResolved();
    } catch (e) {
      setStatus(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid gap-2">
      <Button disabled={busy} variant="ghost" onClick={() => void load()}>
        {t("nearby.versions")}
      </Button>
      {status && <p role="status">{status}</p>}
      {version && (
        <>
          <select
            aria-label={t("nearby.versions")}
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
            variant="outline"
            disabled={busy}
            onClick={() => adopt(version)}
          >
            {t("nearby.useVersion")}
          </Button>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={markdown}
              onChange={(e) => setMarkdown(e.target.checked)}
            />
            Markdown
          </label>
          <textarea
            aria-label={t("nearby.merge")}
            rows={5}
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <Button disabled={busy || !valid} onClick={() => void resolve()}>
            {t("nearby.merge")}
          </Button>
        </>
      )}
    </div>
  );
}
