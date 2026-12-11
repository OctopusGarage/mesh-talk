import assert from "node:assert/strict";
import {
  mkdtemp,
  mkdir,
  writeFile,
  readFile,
  stat,
  rm,
  symlink,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  prepareUbuntuAptSources,
  rewriteUbuntuAptSource,
  rewriteUbuntuAptMirrorList,
} from "./ubuntu-apt-source.mjs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const hosted = {
  GITHUB_ACTIONS: "true",
  RUNNER_ENVIRONMENT: "github-hosted",
  RUNNER_OS: "Linux",
};
// The CLI rejects Windows; its APT mutation boundary requires POSIX file
// ownership/modes and symlinks. Context rejection still runs on every platform.
const posixOnly = {
  skip:
    process.platform === "win32"
      ? "APT mutation requires a POSIX filesystem"
      : false,
};
async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), "mesh-talk-apt-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "etc/apt/sources.list.d"), { recursive: true });
  await writeFile(
    join(root, "etc/os-release"),
    'ID=ubuntu\nVERSION_ID="24.04"\n',
  );
  return root;
}

test(
  "hosted Ubuntu changes known archive and security URIs and preserves signed repository configuration",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    const path = join(root, "etc/apt/sources.list.d/ubuntu.sources");
    const before = `Types: deb\nURIs: http://azure.archive.ubuntu.com/ubuntu/\nSuites: noble noble-updates noble-backports\nComponents: main restricted universe multiverse\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n\nTypes: deb\nURIs: http://security.ubuntu.com/ubuntu/\nSuites: noble-security\nComponents: main restricted universe multiverse\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n`;
    await writeFile(path, before, { mode: 0o640 });
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      1,
    );
    assert.equal(
      await readFile(path, "utf8"),
      `Types: deb\nURIs: https://mirrors.ocf.berkeley.edu/ubuntu/\nSuites: noble noble-updates noble-backports\nComponents: main restricted universe multiverse\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n\nTypes: deb\nURIs: https://mirrors.ocf.berkeley.edu/ubuntu/\nSuites: noble-security\nComponents: main restricted universe multiverse\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n`,
    );
    assert.equal((await stat(path)).mode & 0o777, 0o640);
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      0,
    );
  },
);

test(
  "legacy lists and folded URI fields retain options, comments, other origins and line endings",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    const list = join(root, "etc/apt/sources.list");
    const sources = join(root, "etc/apt/sources.list.d/mixed.sources");
    await writeFile(
      list,
      "# deb http://azure.archive.ubuntu.com/ubuntu noble main\r\ndeb [arch=amd64 signed-by=/keys/ubuntu.gpg] https://azure.archive.ubuntu.com/ubuntu noble main # retain\r\ndeb http://security.ubuntu.com/ubuntu noble-security main\r\ndeb https://azure.archive.ubuntu.com.example/ubuntu noble main\r\n",
    );
    await writeFile(
      sources,
      "Types: deb\nURIs: https://mirror.example/ubuntu\n http://azure.archive.ubuntu.com/ubuntu\nSuites: noble\nSigned-By:\n -----BEGIN PGP PUBLIC KEY BLOCK-----\n http://azure.archive.ubuntu.com/ubuntu\n -----END PGP PUBLIC KEY BLOCK-----\n",
    );
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      2,
    );
    assert.equal(
      await readFile(list, "utf8"),
      "# deb http://azure.archive.ubuntu.com/ubuntu noble main\r\ndeb [arch=amd64 signed-by=/keys/ubuntu.gpg] https://mirrors.ocf.berkeley.edu/ubuntu noble main # retain\r\ndeb https://mirrors.ocf.berkeley.edu/ubuntu noble-security main\r\ndeb https://azure.archive.ubuntu.com.example/ubuntu noble main\r\n",
    );
    assert.equal(
      await readFile(sources, "utf8"),
      "Types: deb\nURIs: https://mirror.example/ubuntu\n https://mirrors.ocf.berkeley.edu/ubuntu\nSuites: noble\nSigned-By:\n -----BEGIN PGP PUBLIC KEY BLOCK-----\n http://azure.archive.ubuntu.com/ubuntu\n -----END PGP PUBLIC KEY BLOCK-----\n",
    );
  },
);

test("unrelated sources keep original bytes and add a deterministic Ubuntu fallback source", async (t) => {
  const root = await fixture(t);
  const path = join(root, "etc/apt/sources.list.d/ubuntu.sources");
  const text =
    "Types: deb\nURIs: https://other.example/ubuntu/ https://mirror.example/ubuntu\nSuites: noble\nSigned-By: /keys/ubuntu.gpg\n";
  await writeFile(path, text);
  assert.equal(
    await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    1,
  );
  assert.equal(await readFile(path, "utf8"), text);
  const fallback = join(root, "etc/apt/sources.list.d/mesh-talk-ubuntu.sources");
  assert.match(await readFile(fallback, "utf8"), /^Types: deb\nURIs: https:\/\/mirrors\.ocf\.berkeley\.edu\/ubuntu\/\n/u);
  assert.equal(
    await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    0,
  );
});

test("blocked third-party hosted sources are disabled before apt update and Ubuntu fallback stays deterministic", async (t) => {
  const root = await fixture(t);
  const blocked = join(root, "etc/apt/sources.list.d/microsoft-prod.list");
  const disabled = `${blocked}.mesh-talk-disabled`;
  await writeFile(
    blocked,
    "deb [arch=amd64 signed-by=/usr/share/keyrings/microsoft.gpg] https://packages.microsoft.com/ubuntu/26.04/prod resolute main\n",
  );
  assert.equal(
    await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    2,
  );
  await assert.rejects(readFile(blocked, "utf8"), /ENOENT/);
  assert.match(await readFile(disabled, "utf8"), /packages\.microsoft\.com/);
  const fallback = join(root, "etc/apt/sources.list.d/mesh-talk-ubuntu.sources");
  assert.match(await readFile(fallback, "utf8"), /^Types: deb\nURIs: https:\/\/mirrors\.ocf\.berkeley\.edu\/ubuntu\/\n/u);
  assert.equal(
    await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    0,
  );
});

test(
  "Ubuntu 22.04 ARM ports retain their architecture-specific signed repository",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    await writeFile(
      join(root, "etc/os-release"),
      'ID=ubuntu\nVERSION_ID="22.04"\n',
    );
    const path = join(root, "etc/apt/sources.list");
    const text =
      "deb [arch=arm64 signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] http://ports.ubuntu.com/ubuntu-ports jammy main universe\ndeb http://ports.ubuntu.com/ubuntu-ports jammy-security main universe\n";
    await writeFile(path, text);
    const original = await stat(path);
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      1,
    );
    assert.equal(
      await readFile(path, "utf8"),
      text.replaceAll(
        "http://ports.ubuntu.com/ubuntu-ports",
        "https://mirrors.ocf.berkeley.edu/ubuntu-ports",
      ),
    );
    assert.notEqual((await stat(path)).ino, original.ino);
    const prepared = await stat(path);
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      0,
    );
    assert.equal((await stat(path)).ino, prepared.ino);
  },
);

test("unsupported Azure URLs fail before any otherwise valid file changes", async (t) => {
  for (const uri of [
    "HTTP://AZURE.ARCHIVE.UBUNTU.COM/ubuntu",
    "ftp://azure.archive.ubuntu.com/ubuntu",
    "http://azure.archive.ubuntu.com/ubuntu/dists",
    "http://azure.archive.ubuntu.com:80/ubuntu",
    "https://user@azure.archive.ubuntu.com/ubuntu",
    "http://azure.archive.ubuntu.com/ubuntu?extra=true",
  ]) {
    const root = await fixture(t);
    const first = join(root, "etc/apt/sources.list");
    const last = join(root, "etc/apt/sources.list.d/z.sources");
    const original = "deb http://azure.archive.ubuntu.com/ubuntu noble main\n";
    await writeFile(first, original);
    await writeFile(last, `URIs: ${uri}\nSuites: noble\n`);
    await assert.rejects(
      prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      /Unsupported Azure APT/,
    );
    assert.equal(await readFile(first, "utf8"), original);
    assert.equal(await readFile(last, "utf8"), `URIs: ${uri}\nSuites: noble\n`);
  }
});

test("non-hosted, non-Linux and non-Ubuntu contexts reject without writes", async (t) => {
  const root = await fixture(t);
  const path = join(root, "etc/apt/sources.list");
  const original = "deb http://azure.archive.ubuntu.com/ubuntu noble main\n";
  await writeFile(path, original);
  for (const [env, platform] of [
    [{}, "linux"],
    [{ ...hosted, RUNNER_ENVIRONMENT: "self-hosted" }, "linux"],
    [hosted, "darwin"],
    [{ ...hosted, RUNNER_OS: "Windows" }, "win32"],
  ]) {
    await assert.rejects(
      prepareUbuntuAptSources({ root, env, platform }),
      /GitHub-hosted Linux runner/,
    );
  }
  await writeFile(join(root, "etc/os-release"), "ID=debian\nID_LIKE=ubuntu\n");
  await assert.rejects(
    prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    /requires Ubuntu/,
  );
  assert.equal(await readFile(path, "utf8"), original);
});

test(
  "a symlinked APT source cannot redirect a privileged replacement",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    const target = join(root, "outside.list");
    const original = "deb http://azure.archive.ubuntu.com/ubuntu noble main\n";
    await writeFile(target, original);
    await symlink(target, join(root, "etc/apt/sources.list.d/ubuntu.list"));
    await assert.rejects(
      prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      /regular file/,
    );
    assert.equal(await readFile(target, "utf8"), original);
  },
);

test("pure deb822 rewriting preserves folded URIs and every signed configuration field", () => {
  const original =
    "# azure.archive.ubuntu.com stays a comment\r\nTypes: deb deb-src\r\nURIs: http://azure.archive.ubuntu.com/ubuntu/ https://mirror.example/ubuntu\r\n https://azure.archive.ubuntu.com/ubuntu\r\nSuites: noble noble-updates\r\nComponents: main universe\r\nSigned-By:\r\n -----BEGIN PGP PUBLIC KEY BLOCK-----\r\n http://azure.archive.ubuntu.com/ubuntu\r\n -----END PGP PUBLIC KEY BLOCK-----\r\n\r\nURIs: http://security.ubuntu.com/ubuntu\r\nSuites: noble-security\r\n";
  const expected =
    "# azure.archive.ubuntu.com stays a comment\r\nTypes: deb deb-src\r\nURIs: https://mirrors.ocf.berkeley.edu/ubuntu/ https://mirror.example/ubuntu\r\n https://mirrors.ocf.berkeley.edu/ubuntu\r\nSuites: noble noble-updates\r\nComponents: main universe\r\nSigned-By:\r\n -----BEGIN PGP PUBLIC KEY BLOCK-----\r\n http://azure.archive.ubuntu.com/ubuntu\r\n -----END PGP PUBLIC KEY BLOCK-----\r\n\r\nURIs: https://mirrors.ocf.berkeley.edu/ubuntu\r\nSuites: noble-security\r\n";
  assert.equal(rewriteUbuntuAptSource(original, true), expected);
  assert.equal(rewriteUbuntuAptSource(expected, true), expected);
});

test("pure legacy rewriting preserves options, unrelated origins and comment URLs", () => {
  const original =
    "deb [arch=amd64 signed-by=/keys/ubuntu.gpg] http://azure.archive.ubuntu.com/ubuntu noble main # http://azure.archive.ubuntu.com/ubuntu\ndeb-src https://azure.archive.ubuntu.com/ubuntu/ noble universe\ndeb http://security.ubuntu.com/ubuntu noble-security main\ndeb https://azure.archive.ubuntu.com.example/ubuntu noble main\n";
  const expected =
    "deb [arch=amd64 signed-by=/keys/ubuntu.gpg] https://mirrors.ocf.berkeley.edu/ubuntu noble main # http://azure.archive.ubuntu.com/ubuntu\ndeb-src https://mirrors.ocf.berkeley.edu/ubuntu/ noble universe\ndeb https://mirrors.ocf.berkeley.edu/ubuntu noble-security main\ndeb https://azure.archive.ubuntu.com.example/ubuntu noble main\n";
  assert.equal(rewriteUbuntuAptSource(original, false), expected);
  assert.equal(rewriteUbuntuAptSource(expected, false), expected);
});

test("pure URI validation rejects unsupported Azure URLs on every platform", () => {
  for (const uri of [
    "ftp://azure.archive.ubuntu.com/ubuntu",
    "http://azure.archive.ubuntu.com/ubuntu/dists",
    "http://azure.archive.ubuntu.com:80/ubuntu",
    "https://user@azure.archive.ubuntu.com/ubuntu",
    "HTTP://AZURE.ARCHIVE.UBUNTU.COM/ubuntu",
    "http://azure.archive.ubuntu.com/ubuntu?x=1",
  ]) {
    assert.throws(
      () => rewriteUbuntuAptSource(`URIs: ${uri}\nSuites: noble\n`, true),
      /Unsupported Azure APT URI/,
    );
    assert.throws(
      () => rewriteUbuntuAptSource(`deb ${uri} noble main\n`, false),
      /Unsupported Azure APT URI/,
    );
  }
});

test("the actual CLI rejects a non-GitHub context before accessing host APT sources", () => {
  const child = spawnSync(
    process.execPath,
    [fileURLToPath(new URL("./ubuntu-apt-source.mjs", import.meta.url))],
    {
      env: { ...process.env, GITHUB_ACTIONS: "false" },
      encoding: "utf8",
    },
  );
  assert.equal(child.error, undefined);
  assert.equal(child.status, 1);
  assert.match(
    child.stderr,
    /requires a disposable GitHub-hosted Linux runner/,
  );
});

test(
  "the runner's referenced local mirror list replaces Ubuntu origins and keeps priorities",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    const source = join(root, "etc/apt/sources.list.d/ubuntu.sources");
    const legacy = join(root, "etc/apt/sources.list");
    const mirror = join(root, "etc/apt/apt-mirrors.txt");
    const signed =
      "Types: deb\nURIs: mirror+file:/etc/apt/apt-mirrors.txt\nSuites: noble noble-updates noble-backports noble-security\nComponents: main universe\nSigned-By: /usr/share/keyrings/ubuntu-archive-keyring.gpg\n";
    await writeFile(source, signed);
    await writeFile(
      legacy,
      "deb mirror+file:/etc/apt/apt-mirrors.txt noble main\n",
    );
    const rows =
      "http://azure.archive.ubuntu.com/ubuntu/\tpriority:1\nhttps://archive.ubuntu.com/ubuntu/\tpriority:2\nhttp://security.ubuntu.com/ubuntu/\tpriority:3\n\n";
    assert.equal(Buffer.byteLength(rows), 144);
    await writeFile(mirror, rows, { mode: 0o640 });
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      1,
    );
    assert.equal(
      await readFile(mirror, "utf8"),
      "https://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:1\nhttps://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:2\nhttps://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:3\n\n",
    );
    assert.equal(await readFile(source, "utf8"), signed);
    assert.equal(
      await readFile(legacy, "utf8"),
      "deb mirror+file:/etc/apt/apt-mirrors.txt noble main\n",
    );
    assert.equal((await stat(mirror)).mode & 0o777, 0o640);
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      0,
    );
  },
);

test("pure mirror-list rewriting preserves priority annotations, comments, security suites and other origins", () => {
  const input =
    "# http://azure.archive.ubuntu.com/ubuntu\nhttp://azure.archive.ubuntu.com/ubuntu/\tpriority:1 arch:amd64\nhttps://archive.ubuntu.com/ubuntu/\tpriority:2\nhttp://security.ubuntu.com/ubuntu/\tpriority:3\nhttps://mirror.example/ubuntu\tpriority:4\n";
  const expected =
    "# http://azure.archive.ubuntu.com/ubuntu\nhttps://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:1 arch:amd64\nhttps://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:2\nhttps://mirrors.ocf.berkeley.edu/ubuntu/\tpriority:3\nhttps://mirror.example/ubuntu\tpriority:4\n";
  assert.equal(rewriteUbuntuAptMirrorList(input), expected);
  assert.equal(rewriteUbuntuAptMirrorList(expected), expected);
});

test("unsafe or unsupported mirror-list references reject in both source formats", () => {
  for (const uri of [
    "mirror+file:/etc/apt/../secrets",
    "mirror+file://host/etc/apt/apt-mirrors.txt",
    "mirror+file:///etc/apt/apt-mirrors.txt",
    "mirror+file:/tmp/mirrors",
    "mirror+https://mirror.example/list",
    "mirror+file:/etc/apt/apt-mirrors.txt?extra=1",
  ]) {
    assert.throws(
      () => rewriteUbuntuAptSource(`URIs: ${uri}\n`, true),
      /Unsupported APT mirror-list reference/,
    );
    assert.throws(
      () => rewriteUbuntuAptSource(`deb ${uri} noble main\n`, false),
      /Unsupported APT mirror-list reference/,
    );
  }
});

test("unreferenced mirror-list files stay untouched while fallback sources are provisioned", async (t) => {
  const root = await fixture(t);
  const mirror = join(root, "etc/apt/apt-mirrors.txt");
  const rows = "http://azure.archive.ubuntu.com/ubuntu priority:1\n";
  await writeFile(mirror, rows);
  assert.equal(
    await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    1,
  );
  assert.equal(await readFile(mirror, "utf8"), rows);
  const fallback = join(root, "etc/apt/sources.list.d/mesh-talk-ubuntu.sources");
  assert.match(await readFile(fallback, "utf8"), /^Types: deb\nURIs: https:\/\/mirrors\.ocf\.berkeley\.edu\/ubuntu\/\n/u);
});

test("a missing referenced mirror list rejects before a valid direct source is changed", async (t) => {
  const root = await fixture(t);
  const direct = join(root, "etc/apt/sources.list");
  const original = "deb http://azure.archive.ubuntu.com/ubuntu noble main\n";
  await writeFile(direct, original);
  await writeFile(
    join(root, "etc/apt/sources.list.d/mirror.sources"),
    "URIs: mirror+file:/etc/apt/apt-mirrors.txt\nSuites: noble\n",
  );
  await assert.rejects(
    prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    /Referenced APT mirror list is missing/,
  );
  assert.equal(await readFile(direct, "utf8"), original);
});

test("a referenced mirror file cannot be a symlink", posixOnly, async (t) => {
  const root = await fixture(t);
  const outside = join(root, "outside-mirrors.txt");
  const original = "http://azure.archive.ubuntu.com/ubuntu priority:1\n";
  await writeFile(outside, original);
  await symlink(outside, join(root, "etc/apt/apt-mirrors.txt"));
  await writeFile(
    join(root, "etc/apt/sources.list"),
    "deb mirror+file:/etc/apt/apt-mirrors.txt noble main\n",
  );
  await assert.rejects(
    prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
    /regular file/,
  );
  assert.equal(await readFile(outside, "utf8"), original);
});

test("malformed active source rows reject regardless of hostname text", () => {
  for (const row of ["deb", "deb-src", "deb [arch=amd64]"]) {
    assert.throws(
      () => rewriteUbuntuAptSource(`${row}\n`, false),
      /Unsupported APT/,
    );
  }
});

test("host matching ignores Azure text in credentials, paths, queries and lookalike hosts", () => {
  for (const uri of [
    "https://azure.archive.ubuntu.com.example/ubuntu",
    "https://notazure.archive.ubuntu.com/ubuntu",
    "https://us-east-2.ec2.archive.ubuntu.com.example/ubuntu",
    "https://us-east-2.ec2.archive.ubuntu.com@mirror.example/ubuntu",
    "https://azure.archive.ubuntu.com@mirror.example/ubuntu",
    "https://mirror.example/azure.archive.ubuntu.com",
    "https://mirror.example/ubuntu?host=azure.archive.ubuntu.com",
  ]) {
    const source = `deb ${uri} noble main\n`;
    assert.equal(rewriteUbuntuAptSource(source, false), source);
    const deb822 = `URIs: ${uri}\n`;
    assert.equal(rewriteUbuntuAptSource(deb822, true), deb822);
    assert.equal(rewriteUbuntuAptMirrorList(`${uri}\n`), `${uri}\n`);
  }
});

test("invalid URI tokens reject in source fields and mirror lists", () => {
  for (const uri of ["not-a-url", "http://[invalid]/ubuntu"]) {
    assert.throws(
      () => rewriteUbuntuAptSource(`deb ${uri} noble main\n`, false),
      /Unsupported APT URI/,
    );
    assert.throws(
      () => rewriteUbuntuAptSource(`URIs: ${uri}\n`, true),
      /Unsupported APT URI/,
    );
    assert.throws(
      () => rewriteUbuntuAptMirrorList(`${uri}\n`),
      /Unsupported APT URI/,
    );
  }
});

test("all exact Ubuntu archive origins use the independent signed normal or ports mirror", () => {
  for (const [host, path] of [
    ["azure.archive.ubuntu.com", "ubuntu"],
    ["us-east-2.ec2.archive.ubuntu.com", "ubuntu"],
    ["archive.ubuntu.com", "ubuntu"],
    ["security.ubuntu.com", "ubuntu"],
    ["ports.ubuntu.com", "ubuntu-ports"],
  ]) {
    for (const scheme of ["http", "https"]) {
      for (const slash of ["", "/"]) {
        const uri = `${scheme}://${host}/${path}${slash}`;
        const destination = `https://mirrors.ocf.berkeley.edu/${path}${slash}`;
        const source = `deb [arch=arm64 signed-by=/keys/ubuntu.gpg] ${uri} jammy-security main universe # ${uri}\n`;
        assert.equal(
          rewriteUbuntuAptSource(source, false),
          source.replace(uri, destination),
        );
        const deb822 = `Types: deb deb-src\nURIs: ${uri}\nSuites: resolute resolute-security\nArchitectures: arm64\nComponents: main universe\nSigned-By: /keys/ubuntu.gpg\n`;
        assert.equal(
          rewriteUbuntuAptSource(deb822, true),
          deb822.replace(uri, destination),
        );
        assert.equal(
          rewriteUbuntuAptMirrorList(`${uri}\tpriority:1 arch:arm64\n`),
          `${destination}\tpriority:1 arch:arm64\n`,
        );
      }
    }
  }
});

test("every malformed known Ubuntu origin rejects before any source is replaced", async (t) => {
  for (const [host, path] of [
    ["azure.archive.ubuntu.com", "ubuntu"],
    ["us-east-2.ec2.archive.ubuntu.com", "ubuntu"],
    ["archive.ubuntu.com", "ubuntu"],
    ["security.ubuntu.com", "ubuntu"],
    ["ports.ubuntu.com", "ubuntu-ports"],
  ]) {
    for (const uri of [
      `HTTP://${host.toUpperCase()}/${path}`,
      `ftp://${host}/${path}`,
      `http://${host}:80/${path}`,
      `https://user@${host}/${path}`,
      `https://${host}/${path}/dists`,
      `https://${host}/${path}?x=1`,
      `https://${host}/${path}#fragment`,
      `https://${host}/${path === "ubuntu" ? "ubuntu-ports" : "ubuntu"}`,
    ]) {
      const root = await fixture(t);
      const first = join(root, "etc/apt/sources.list");
      const last = join(root, "etc/apt/sources.list.d/z.sources");
      const original =
        "deb http://azure.archive.ubuntu.com/ubuntu noble main\n";
      await writeFile(first, original);
      await writeFile(last, `URIs: ${uri}\nSuites: noble\n`);
      await assert.rejects(
        prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
        /Unsupported .*APT URI/,
      );
      assert.equal(await readFile(first, "utf8"), original);
      assert.equal(
        await readFile(last, "utf8"),
        `URIs: ${uri}\nSuites: noble\n`,
      );
    }
  }
});

test(
  "the observed EC2 source and referenced mirror list preserve signing, priority and idempotence",
  posixOnly,
  async (t) => {
    const root = await fixture(t);
    const source = join(root, "etc/apt/sources.list.d/ubuntu.sources");
    const mirror = join(root, "etc/apt/apt-mirrors.txt");
    const before =
      "Types: deb\nURIs: http://us-east-2.ec2.archive.ubuntu.com/ubuntu/\nSuites: noble noble-updates noble-backports\nComponents: main universe\nSigned-By: /keys/ubuntu.gpg\n\nTypes: deb\nURIs: mirror+file:/etc/apt/apt-mirrors.txt\nSuites: noble-security\nSigned-By: /keys/ubuntu.gpg\n";
    const rows =
      "http://us-east-2.ec2.archive.ubuntu.com/ubuntu/\tpriority:1\nhttps://mirror.example/ubuntu/\tpriority:2\n";
    await writeFile(source, before, { mode: 0o640 });
    await writeFile(mirror, rows, { mode: 0o600 });
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      2,
    );
    const origin = "http://us-east-2.ec2.archive.ubuntu.com/ubuntu/";
    const destination = "https://mirrors.ocf.berkeley.edu/ubuntu/";
    assert.equal(
      await readFile(source, "utf8"),
      before.replace(origin, destination),
    );
    assert.equal(
      await readFile(mirror, "utf8"),
      rows.replace(origin, destination),
    );
    assert.equal((await stat(source)).mode & 0o777, 0o640);
    assert.equal((await stat(mirror)).mode & 0o777, 0o600);
    assert.equal(
      await prepareUbuntuAptSources({ root, env: hosted, platform: "linux" }),
      0,
    );
  },
);
