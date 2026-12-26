import { useState, Fragment, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { unpackForumBody, type ForumImage } from "./forumContent";

import { splitPostTitle } from "./postPresentation";

function PostLink({ url, label }: { url: string; label: string }) {
  const { t } = useTranslation();
  const [failed, fail] = useState(false);
  return (
    <>
      <button
        type="button"
        className="max-w-full text-primary underline [overflow-wrap:anywhere]"
        title={url}
        onClick={() => {
          fail(false);
          void openUrl(url).catch(() => fail(true));
        }}
      >
        {label}
      </button>
      {failed && (
        <span
          role="alert"
          className="block select-text text-sm text-destructive"
        >
          {t("nearby.linkFailed")} {url}
        </span>
      )}
    </>
  );
}
function inline(
  text: string,
  images: ForumImage[],
  displayed: Set<string>,
  photoLabel: string,
): ReactNode[] {
  const tokens =
    /(!?)\[([^\]\n]*)\]\(([^)\s]+)\)|\*\*([^*\n]+)\*\*|\*([^*\n]+)\*|_([^_\n]+)_|`([^`\n]+)`/g;
  const result: ReactNode[] = [];
  let pos = 0;
  for (const m of text.matchAll(tokens)) {
    result.push(text.slice(pos, m.index));
    pos = m.index + m[0].length;
    if (m[3] && m[1]) {
      const image = images.find(
        (i) =>
          i.data &&
          !displayed.has(i.digest) &&
          m[3] === "mesh-image:" + i.digest,
      );
      if (image) displayed.add(image.digest);
      result.push(
        image ? (
          <img
            key={m.index}
            src={"data:image/jpeg;base64," + image.data}
            alt={m[2]}
            className="my-2 max-h-96 max-w-full rounded object-contain"
          />
        ) : (
          m[2] || photoLabel
        ),
      );
    } else if (m[3]) {
      let url: URL | undefined;
      try {
        url = new URL(m[3]);
      } catch {
        /* malformed links stay readable */
      }
      result.push(
        url && /^https?:$/.test(url.protocol) ? (
          <PostLink
            key={m.index + url.href}
            url={url.href}
            label={m[2] || url.href}
          />
        ) : (
          m[0]
        ),
      );
    } else if (m[4]) result.push(<strong key={m.index}>{m[4]}</strong>);
    else if (m[7]) result.push(<code key={m.index}>{m[7]}</code>);
    else result.push(<em key={m.index}>{m[5] ?? m[6]}</em>);
  }
  result.push(text.slice(pos));
  return result;
}

export function ForumBody({
  body,
  images = [],
  markdown = false,
}: {
  body: string;
  images?: string[];
  markdown?: boolean;
}) {
  const { t } = useTranslation();
  const doc = unpackForumBody(body, images, markdown);
  if (!doc.markdown) {
    const plain = splitPostTitle(body, false);
    return (
      <>
        {plain.title && (
          <h2 dir="auto" className="break-words text-xl font-semibold">
            {plain.title}
          </h2>
        )}
        <p dir="auto" className="whitespace-pre-wrap break-words">
          {plain.text}
        </p>
      </>
    );
  }
  const displayed = new Set<string>();
  const renderInline = (text: string) =>
    inline(text, doc.images, displayed, t("message.image"));
  const lines = doc.text.split(/\r?\n/);
  const nodes: ReactNode[] = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i],
      key = i;
    if (line.startsWith("```")) {
      const code = [];
      while (++i < lines.length && !lines[i].startsWith("```"))
        code.push(lines[i]);
      nodes.push(
        <pre key={key} className="overflow-x-auto rounded bg-muted p-2">
          <code>{code.join("\n")}</code>
        </pre>,
      );
    } else if (/^#{1,6} /.test(line)) {
      const level = line.indexOf(" ");
      const Heading = (["h2", "h3", "h4", "h5", "h6", "h6"] as const)[
        level - 1
      ];
      nodes.push(
        <Heading key={key} className="font-semibold">
          {renderInline(line.slice(level + 1))}
        </Heading>,
      );
    } else if (/^> ?/.test(line))
      nodes.push(
        <blockquote key={key} className="border-s-2 ps-3">
          {renderInline(line.replace(/^> ?/, ""))}
        </blockquote>,
      );
    else if (/^(?:[-*]|\d+\.) /.test(line)) {
      const ordered = /^\d/.test(line),
        List = ordered ? "ol" : "ul",
        pattern = ordered ? /^\d+\. / : /^[-*] /;
      const items = [];
      do {
        items.push(
          <li key={i}>{renderInline(lines[i].replace(pattern, ""))}</li>,
        );
        i++;
      } while (i < lines.length && pattern.test(lines[i]));
      i--;
      nodes.push(
        <List
          key={key}
          className={ordered ? "ms-5 list-decimal" : "ms-5 list-disc"}
        >
          {items}
        </List>,
      );
    } else
      nodes.push(
        <Fragment key={key}>
          {line ? <p>{renderInline(line)}</p> : <br />}
        </Fragment>,
      );
  }
  return (
    <div
      dir="auto"
      className="grid min-w-0 gap-1.5 whitespace-pre-wrap break-words text-sm leading-6 [&_h2]:text-xl [&_h2]:leading-7 [&_h3]:text-lg"
    >
      {nodes}
    </div>
  );
}
