// Preserve signed APT configuration while avoiding the Ubuntu DNS namespace.
import {
  lstat,
  readFile,
  readdir,
  open,
  rename,
  unlink,
  writeFile,
} from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { fileURLToPath } from "node:url";
import { assertHostedUbuntu } from "./runner-storage.mjs";

function archiveUri(uri) {
  let parsed;
  try {
    parsed = new URL(uri);
  } catch {
    throw new Error("Unsupported APT URI");
  }
  const paths = {
    "azure.archive.ubuntu.com": "ubuntu",
    "us-east-2.ec2.archive.ubuntu.com": "ubuntu",
    "archive.ubuntu.com": "ubuntu",
    "security.ubuntu.com": "ubuntu",
    "ports.ubuntu.com": "ubuntu-ports",
  };
  if (!Object.hasOwn(paths, parsed.hostname)) return uri;
  const path = paths[parsed.hostname];
  const prefix = `https://mirrors.ocf.berkeley.edu/${path}`;
  if (
    uri === `http://${parsed.hostname}/${path}` ||
    uri === `https://${parsed.hostname}/${path}`
  )
    return prefix;
  if (
    uri === `http://${parsed.hostname}/${path}/` ||
    uri === `https://${parsed.hostname}/${path}/`
  )
    return `${prefix}/`;
  throw new Error(
    `Unsupported ${parsed.hostname === "azure.archive.ubuntu.com" ? "Azure " : "Ubuntu "}APT URI`,
  );
}

const ubuntuArchiveUris = new Set([
  "https://mirrors.ocf.berkeley.edu/ubuntu",
  "https://mirrors.ocf.berkeley.edu/ubuntu/",
  "https://mirrors.ocf.berkeley.edu/ubuntu-ports",
  "https://mirrors.ocf.berkeley.edu/ubuntu-ports/",
  "http://azure.archive.ubuntu.com/ubuntu",
  "http://azure.archive.ubuntu.com/ubuntu/",
  "https://azure.archive.ubuntu.com/ubuntu",
  "https://azure.archive.ubuntu.com/ubuntu/",
  "http://us-east-2.ec2.archive.ubuntu.com/ubuntu",
  "http://us-east-2.ec2.archive.ubuntu.com/ubuntu/",
  "https://us-east-2.ec2.archive.ubuntu.com/ubuntu",
  "https://us-east-2.ec2.archive.ubuntu.com/ubuntu/",
  "http://archive.ubuntu.com/ubuntu",
  "http://archive.ubuntu.com/ubuntu/",
  "https://archive.ubuntu.com/ubuntu",
  "https://archive.ubuntu.com/ubuntu/",
  "http://security.ubuntu.com/ubuntu",
  "http://security.ubuntu.com/ubuntu/",
  "https://security.ubuntu.com/ubuntu",
  "https://security.ubuntu.com/ubuntu/",
  "http://ports.ubuntu.com/ubuntu-ports",
  "http://ports.ubuntu.com/ubuntu-ports/",
  "https://ports.ubuntu.com/ubuntu-ports",
  "https://ports.ubuntu.com/ubuntu-ports/",
]);
const blockedHostedAptHosts = new Set(["packages.microsoft.com"]);

function parseOsRelease(text) {
  const fields = new Map();
  for (const line of text.split("\n")) {
    const row = /^([A-Z0-9_]+)=(.*)$/u.exec(line);
    if (!row) continue;
    const [, key, raw] = row;
    fields.set(key, raw.replace(/^"(.*)"$/u, "$1"));
  }
  return fields;
}

function hostedUbuntuSuite(text) {
  const fields = parseOsRelease(text);
  const version = fields.get("VERSION_ID");
  const inferred = new Map([
    ["22.04", "jammy"],
    ["24.04", "noble"],
    ["26.04", "resolute"],
  ]);
  const codename =
    fields.get("UBUNTU_CODENAME") ||
    fields.get("VERSION_CODENAME") ||
    inferred.get(version);
  if (!codename || !/^[a-z][a-z0-9-]*$/u.test(codename))
    throw new Error("Missing Ubuntu suite codename");
  return codename;
}

function sourceUris(text, deb822) {
  const uris = [];
  let uriField = false;
  for (const line of text.split(/\r?\n/u)) {
    if (!line.trim() || /^[ \t]*#/.test(line)) {
      uriField = false;
      continue;
    }
    if (!deb822) {
      const row =
        /^([ \t]*deb(?:-src)?[ \t]+(?:\[[^\]\r\n]*\][ \t]+)?)(\S+)(.*)$/.exec(
          line,
        );
      if (row) uris.push(row[2]);
      continue;
    }
    const field = /^([A-Za-z][A-Za-z0-9-]*:[ \t]*)(.*)$/.exec(line);
    if (field) {
      uriField = field[1].split(":")[0].toLowerCase() === "uris";
      if (uriField) uris.push(...field[2].trim().split(/[ \t]+/u).filter(Boolean));
      continue;
    }
    if (uriField && /^[ \t]/.test(line))
      uris.push(...line.trim().split(/[ \t]+/u).filter(Boolean));
  }
  return uris;
}

function hasHostedUbuntuSource(text, deb822) {
  return sourceUris(text, deb822).some((uri) => {
    if (uri.startsWith("mirror+file:")) return true;
    return ubuntuArchiveUris.has(uri);
  });
}

function hasBlockedHostedSource(text, deb822) {
  return sourceUris(text, deb822).some((uri) => {
    try {
      return blockedHostedAptHosts.has(new URL(uri).hostname);
    } catch {
      return false;
    }
  });
}

const localMirrorLists = new Set(["/etc/apt/apt-mirrors.txt"]);
function sourceUri(uri, references) {
  if (/^mirror/i.test(uri)) {
    const path = uri.slice("mirror+file:".length);
    if (!uri.startsWith("mirror+file:") || !localMirrorLists.has(path)) {
      throw new Error("Unsupported APT mirror-list reference");
    }
    references?.add(path);
    return uri;
  }
  return archiveUri(uri);
}
export function rewriteUbuntuAptSource(text, deb822) {
  return rewriteSource(text, deb822);
}
function rewriteSource(text, deb822, references) {
  const rewrite = (uri) => sourceUri(uri, references);
  let uriField = false;
  return text
    .split(/(?<=\n)/u)
    .map((line) => {
      const ending = /[\r\n]*$/.exec(line)[0];
      const body = line.slice(0, line.length - ending.length);
      if (!body.trim()) {
        uriField = false;
        return line;
      }
      if (/^[ \t]*#/.test(body)) return line;
      if (!deb822) {
        const row =
          /^([ \t]*deb(?:-src)?[ \t]+(?:\[[^\]\r\n]*\][ \t]+)?)(\S+)(.*)$/.exec(
            body,
          );
        if (!row) {
          if (/^[ \t]*deb(?:-src)?\b/.test(body)) {
            throw new Error("Unsupported APT source line");
          }
          return line;
        }
        return `${row[1]}${rewrite(row[2])}${row[3]}${ending}`;
      }
      const field = /^([A-Za-z][A-Za-z0-9-]*:[ \t]*)(.*)$/.exec(body);
      if (field) {
        uriField = field[1].split(":")[0].toLowerCase() === "uris";
        return uriField
          ? `${field[1]}${field[2].replace(/\S+/g, rewrite)}${ending}`
          : line;
      }
      return uriField && /^[ \t]/.test(body)
        ? body.replace(/\S+/g, rewrite) + ending
        : line;
    })
    .join("");
}

export function rewriteUbuntuAptMirrorList(text) {
  return text
    .split(/(?<=\n)/u)
    .map((line) => {
      if (/^[ \t]*(?:#|$)/.test(line)) return line;
      return line.replace(
        /^([ \t]*)(\S+)/,
        (_, space, uri) => space + archiveUri(uri),
      );
    })
    .join("");
}

async function referencedMirrorFile(root, reference) {
  let parent = root;
  for (const part of reference.slice(1).split("/").slice(0, -1)) {
    parent = join(parent, part);
    if (!(await lstat(parent)).isDirectory()) {
      throw new Error("APT mirror-list directory must not be a symlink");
    }
  }
  const path = join(root, reference.slice(1));
  const info = await regularFile(path);
  if (!info) throw new Error("Referenced APT mirror list is missing");
  return { path, info };
}

async function regularFile(path) {
  try {
    const info = await lstat(path);
    if (!info.isFile()) throw new Error("APT source must be a regular file");
    return info;
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

export async function prepareUbuntuAptSources({
  root = "/",
  env = process.env,
  platform = process.platform,
} = {}) {
  await assertHostedUbuntu({ root, env, platform });
  const apt = join(root, "etc/apt");
  const files = [join(apt, "sources.list")];
  const directory = join(apt, "sources.list.d");
  try {
    const info = await lstat(directory);
    if (!info.isDirectory())
      throw new Error("APT sources directory must not be a symlink");
    files.push(
      ...(await readdir(directory))
        .filter((name) => /\.(?:sources|list)$/.test(name))
        .sort()
        .map((name) => join(directory, name)),
    );
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  const changes = [];
  const disabled = [];
  const references = new Set();
  let hasUbuntuSource = false;
  // Validate every candidate before replacing any source file.
  for (const path of files) {
    const info = await regularFile(path);
    if (!info) continue;
    const before = await readFile(path, "utf8");
    const deb822 = path.endsWith(".sources");
    if (hasHostedUbuntuSource(before, deb822))
      hasUbuntuSource = true;
    if (hasBlockedHostedSource(before, deb822) && !hasHostedUbuntuSource(before, deb822)) {
      disabled.push({ path, destination: `${path}.mesh-talk-disabled` });
      continue;
    }
    const after = rewriteSource(before, deb822, references);
    if (after !== before) changes.push({ path, info, after });
  }
  for (const reference of references) {
    const { path, info } = await referencedMirrorFile(root, reference);
    const before = await readFile(path, "utf8");
    const after = rewriteUbuntuAptMirrorList(before);
    if (after !== before) changes.push({ path, info, after });
  }
  if (!hasUbuntuSource) {
    const suite = hostedUbuntuSuite(await readFile(join(root, "etc/os-release"), "utf8"));
    const fallback = join(apt, "sources.list.d/mesh-talk-ubuntu.sources");
    const content = `Types: deb
URIs: https://mirrors.ocf.berkeley.edu/ubuntu/
Suites: ${suite} ${suite}-updates ${suite}-backports
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg

Types: deb
URIs: https://mirrors.ocf.berkeley.edu/ubuntu/
Suites: ${suite}-security
Components: main restricted universe multiverse
Signed-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg
`;
    const info = await regularFile(fallback);
    if (!info || (await readFile(fallback, "utf8")) !== content) {
      await writeFile(fallback, content, { mode: 0o644 });
      changes.push({ path: fallback, info: info ?? await lstat(fallback), after: content });
    }
  }
  for (const { path, info, after } of changes) {
    const temporary = join(dirname(path), `.mesh-talk-apt-${randomUUID()}`);
    try {
      const file = await open(temporary, "wx", info.mode & 0o7777);
      try {
        await file.writeFile(after, "utf8");
        await file.chown(info.uid, info.gid);
        await file.chmod(info.mode & 0o7777);
        await file.sync();
      } finally {
        await file.close();
      }
      await rename(temporary, path);
    } finally {
      await unlink(temporary).catch((error) => {
        if (error.code !== "ENOENT") throw error;
      });
    }
  }
  for (const { path, destination } of disabled) await rename(path, destination);
  return changes.length + disabled.length;
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  if (process.argv.length !== 2)
    throw new Error("Usage: ubuntu-apt-source.mjs");
  console.log(
    `Prepared signed Ubuntu mirror in ${await prepareUbuntuAptSources()} APT source file(s)`,
  );
}
