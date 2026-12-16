import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

export const postsDirectory = fileURLToPath(new URL("posts/", import.meta.url));
export const categoryPath = (name) => name.toLowerCase().replaceAll(" ", "-");
const fields = new Set([
  "date",
  "category",
  "kind",
  "revision",
  "evidence",
  "illustration",
]);

function parsePost(filename, raw) {
  const slug = filename.slice(0, -3);
  const fail = (message) => {
    throw Error(filename + ": " + message);
  };
  if (!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(slug)) fail("invalid blog slug");
  const match = raw
    .replaceAll("\r\n", "\n")
    .match(/^---\n([\s\S]+?)\n---\n([\s\S]+)$/);
  if (!match) fail("expected front matter");
  const meta = {};
  for (const line of match[1].split("\n")) {
    const [, key, value] = /^([a-z]+): +(.+)$/.exec(line) ?? [];
    if (!fields.has(key) || Object.hasOwn(meta, key) || !value.trim())
      fail("invalid field " + line);
    meta[key] = value.trim();
  }
  const { date, category, kind = "Essay", revision, illustration } = meta;
  if (
    !/^\d{4}-\d\d-\d\d$/.test(date) ||
    !Number.isFinite(Date.parse(date)) ||
    new Date(date).toISOString().slice(0, 10) !== date
  )
    fail("invalid publication date");
  if (!/^[A-Z][A-Za-z0-9]*(?: [A-Za-z0-9]+)*$/.test(category ?? ""))
    fail("invalid category");
  if (
    ![
      "Essay",
      "Guide",
      "Case study",
      "Proposal",
      "Research",
      "Retrospective",
    ].includes(kind)
  )
    fail("invalid kind");
  if (illustration && illustration !== "handoff") fail("unknown illustration");
  if (revision && !/^[a-f0-9]{40}$/.test(revision))
    fail("use a full commit SHA");
  const evidence = meta.evidence?.split(/,\s*/) ?? [];
  if (
    evidence.length &&
    (!revision ||
      evidence.some(
        (path) =>
          !/^(?:[a-zA-Z0-9_-]+\/)*[a-zA-Z0-9_-]+(?:\.[a-zA-Z0-9_-]+)+$/.test(
            path,
          ),
      ))
  )
    fail("invalid snapshot evidence");
  const source = match[2].trim();
  if (
    /github\.com\/OctopusGarage\/mesh-talk\/(?:blob|tree)\/(?:main|HEAD)\//i.test(
      source,
    )
  )
    fail("pin historical links to a commit");
  const [heading, intro, ...paragraphs] = source.split(/\n[ \t]*\n+/);
  const title = /^# (.+)$/.exec(heading)?.[1];
  const body = paragraphs.join("\n\n");
  if (!title || !intro || !body) fail("expected title, introduction and body");
  return {
    slug,
    category,
    kind,
    date,
    revision,
    evidence,
    illustration,
    source,
    title,
    summary: intro.replace(/\s+/g, " "),
    body,
    minutes: Math.ceil(source.split(/\s+/).length / 220),
  };
}

export async function readPosts(directory = postsDirectory) {
  const files = (await readdir(directory)).filter((name) =>
    name.endsWith(".md"),
  );
  const posts = await Promise.all(
    files.map(async (file) =>
      parsePost(file, await readFile(join(directory, file), "utf8")),
    ),
  );
  if (!posts.length) throw Error("Empty blog");
  const routes = new Map([
    ["archive", "Archive"],
    ["all", "All"],
  ]);
  for (const { slug, category } of posts) {
    const path = categoryPath(category);
    if (
      (routes.has(path) && routes.get(path) !== category) ||
      ["archive", "all"].includes(path)
    )
      throw Error("Conflicting category: " + category);
    routes.set(path, category);
    if (routes.has(slug)) throw Error("Conflicting blog route: " + slug);
    routes.set(slug, null);
  }
  return posts.sort(
    (a, b) =>
      b.date.localeCompare(a.date) || a.slug.localeCompare(b.slug, "en"),
  );
}
