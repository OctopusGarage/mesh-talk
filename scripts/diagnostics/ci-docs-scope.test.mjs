import assert from "node:assert/strict";
import test from "node:test";
import {
  mkdtemp,
  mkdir,
  writeFile,
  rm,
  readFile,
  copyFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { execFileSync, spawnSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { contractFiles } from "../validation/contracts.mjs";
const modulePath = fileURLToPath(
  new URL("../ci/docs-scope.mjs", import.meta.url),
);
const repository = fileURLToPath(new URL("../../", import.meta.url));
const git = (root, ...args) =>
  execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
async function fixture(
  t,
  change = async (root) => writeFile(path.join(root, "docs/story.md"), "new"),
  setup,
) {
  const root = await mkdtemp(path.join(tmpdir(), "docs-scope-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  git(root, "init", "-q", "-b", "main");
  git(root, "config", "user.email", "test@example.com");
  git(root, "config", "user.name", "Test");
  git(root, "config", "commit.gpgsign", "false");
  git(root, "config", "core.hooksPath", path.join(root, "no-hooks"));
  for (const file of contractFiles) {
    await mkdir(path.dirname(path.join(root, file)), { recursive: true });
    await writeFile(
      path.join(root, file),
      JSON.stringify({ schema: 1, contracts: [] }),
    );
  }
  await writeFile(path.join(root, ".gitleaks.toml"), "initial");
  await mkdir(path.join(root, "docs"), { recursive: true });
  await writeFile(path.join(root, "docs/story.md"), "old");
  for (const directory of ["frontend", "tools/help"]) {
    await mkdir(path.join(root, directory), { recursive: true });
    const manifest = {
      name: "fixture",
      scripts: { test: "node --test" },
      dependencies: { zod: "4.6.6" },
    };
    await writeFile(
      path.join(root, directory, "package.json"),
      JSON.stringify(manifest),
    );
    await writeFile(
      path.join(root, directory, "package-lock.json"),
      JSON.stringify({ lockfileVersion: 3, packages: { "": manifest } }),
    );
  }
  if (setup) await setup(root);
  git(root, "add", ".");
  git(root, "commit", "-qm", "base");
  const base = git(root, "rev-parse", "HEAD");
  git(root, "checkout", "-qb", "topic");
  await change(root);
  git(root, "add", "-A");
  git(root, "commit", "--allow-empty", "-qm", "change");
  const head = git(root, "rev-parse", "HEAD");
  git(root, "checkout", "-q", "main");
  await writeFile(path.join(root, "base-marker"), "base");
  git(root, "add", ".");
  git(root, "commit", "-qm", "base advance");
  const mergeBase = git(root, "rev-parse", "HEAD");
  git(root, "merge", "--no-ff", "-qm", "merge", "topic");
  const source = git(root, "rev-parse", "HEAD");
  const env = {
    GITHUB_EVENT_NAME: "pull_request",
    GITHUB_SHA: source,
    GITHUB_REPOSITORY: "owner/repo",
    GITHUB_REF: "refs/pull/1/merge",
  };
  const event = {
    repository: { full_name: "owner/repo" },
    pull_request: {
      number: 1,
      base: { ref: "main", sha: mergeBase, repo: { full_name: "owner/repo" } },
      head: { sha: head, repo: { full_name: "owner/repo" } },
    },
  };
  return { root, env, event, base, head, source };
}
// Git trees can contain names that the host filesystem cannot materialize.
// Build both commits through the index, retaining the exact tested merge proof.
async function gitEntryFixture(t, file, mode = "100644") {
  const f = await fixture(t, async () => {});
  // Match hosts that cannot observe executable bits or create native symlinks.
  git(f.root, "config", "core.filemode", "false");
  git(f.root, "config", "core.symlinks", "false");
  // Windows also validates index paths. Only this disposable object fixture
  // admits the deliberately invalid name; it never checks that entry out.
  git(f.root, "config", "core.protectNTFS", "false");
  const blob = execFileSync("git", ["hash-object", "-w", "--stdin"], {
    cwd: f.root,
    encoding: "utf8",
    input: "changed",
  }).trim();
  function treeWithPath(commit) {
    git(f.root, "read-tree", commit);
    execFileSync("git", ["update-index", "-z", "--index-info"], {
      cwd: f.root,
      input: `${mode} ${blob}\t${file}\0`,
    });
    return git(f.root, "write-tree");
  }
  const head = git(
    f.root,
    "commit-tree",
    treeWithPath(f.head),
    "-p",
    f.base,
    "-m",
    "raw path head",
  );
  const source = git(
    f.root,
    "commit-tree",
    treeWithPath(f.source),
    "-p",
    f.event.pull_request.base.sha,
    "-p",
    head,
    "-m",
    "raw path merge",
  );
  git(f.root, "update-ref", "refs/heads/topic", head);
  git(f.root, "update-ref", "HEAD", source);
  f.head = head;
  f.source = source;
  f.env.GITHUB_SHA = source;
  f.event.pull_request.head.sha = head;
  return f;
}
async function resolve(options) {
  const { resolveScope } = await import("../ci/docs-scope.mjs");
  return resolveScope(options);
}
test("real merge admits unowned prose and preserves exact source delta", async (t) => {
  const f = await fixture(t);
  const d = await resolve(f);
  assert.equal(d.full, false);
  assert.deepEqual(d.files, ["docs/story.md"]);
  assert.equal(d.source, f.source);
  assert.equal(d.base, f.event.pull_request.base.sha);
});
test("rejects forged merge source metadata", async (t) => {
  const f = await fixture(t);
  f.env.GITHUB_SHA = f.head;
  await assert.rejects(resolve(f));
});
for (const name of [
  "push",
  "schedule",
  "workflow_dispatch",
  "local",
])
  test(`${name} always selects full`, async (t) => {
    const f = await fixture(t);
    f.env.GITHUB_EVENT_NAME = name;
    assert.equal((await resolve(f)).full, true);
  });
for (const file of [
  "code.rs",
  "docs/help/story.md",
  "docs/evals/story.md",
  "docs/ci-maintenance.md",
  "docs/quality-gates.md",
  "docs/testing-feedback-loop.md",
  "docs/ai-coding-reliability.md",
  "docs/implementation-status.md",
  "docs/development/documentation-guidelines.md",
  "docs/development/conventions.md",
  "docs/development/completion-criteria.md",
  "docs/development/testing-guidelines.md",
  "docs/.hidden.md",
  "docs/a\nb.md",
])
  test(`full for ${JSON.stringify(file)}`, async (t) => {
    const f = file.includes("\n")
      ? await gitEntryFixture(t, file)
      : await fixture(t, async (root) => {
          await mkdir(path.dirname(path.join(root, file)), { recursive: true });
          await writeFile(path.join(root, file), "changed");
        });
    if (file.includes("\n"))
      await assert.rejects(readFile(path.join(f.root, file)), {
        code: "ENOENT",
      });
    const decision = await resolve(f);
    assert.deepEqual(decision.files, [file]);
    assert.equal(decision.full, true);
  });
for (const mutation of ["delete", "rename", "empty", "executable", "symlink"])
  test(`full for ${mutation}`, async (t) => {
    const mode =
      mutation === "executable"
        ? "100755"
        : mutation === "symlink"
          ? "120000"
          : null;
    const f = mode
      ? await gitEntryFixture(t, "docs/story.md", mode)
      : await fixture(t, async (root) => {
          const file = path.join(root, "docs/story.md");
          if (mutation === "delete") await rm(file);
          if (mutation === "rename") {
            await rm(file);
            await writeFile(path.join(root, "docs/renamed.md"), "old");
          }
        });
    const decision = await resolve(f);
    if (mode) {
      const raw = git(
        f.root,
        "diff",
        "--raw",
        "--no-abbrev",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "-z",
        f.event.pull_request.base.sha,
        f.source,
        "--",
      );
      assert.match(
        raw,
        new RegExp(
          `^:100644 ${mode} [a-f0-9]{40} [a-f0-9]{40} ${mode === "120000" ? "T" : "M"}\\0docs/story\\.md\\0$`,
          "u",
        ),
      );
      assert.deepEqual(decision.files, ["docs/story.md"]);
      assert.equal(
        decision.reason,
        "non-prose or empty delta requires full verification",
      );
    }
    assert.equal(decision.full, true);
  });
for (const field of ["base", "head", "repository", "ref", "shallow"])
  test(`reject invalid ${field}`, async (t) => {
    const f = await fixture(t);
    if (field === "base") f.event.pull_request.base.sha = f.head;
    if (field === "head") f.event.pull_request.head.sha = f.base;
    if (field === "repository")
      f.event.pull_request.base.repo.full_name = "other/repo";
    if (field === "ref") f.env.GITHUB_REF = "refs/heads/main";
    if (field === "shallow")
      await writeFile(path.join(f.root, ".git/shallow"), f.source + "\n");
    await assert.rejects(resolve(f));
  });
test("base other than main selects full", async (t) => {
  const f = await fixture(t);
  f.event.pull_request.base.ref = "release";
  assert.equal((await resolve(f)).full, true);
});
test("owner and capability authority require full", async (t) => {
  for (const kind of ["owner", "guide", "invariant"]) {
    const f = await fixture(t);
    const c = {
      id: "test-owner",
      paths: kind === "owner" ? ["docs/story.md"] : ["code/"],
      node: ["scripts/test.mjs"],
    };
    if (kind !== "owner")
      c.capability = {
        summary: "Example",
        guide: kind === "guide" ? "docs/story.md#intro" : "docs/other.md",
        invariants: [
          {
            name: "Invariant",
            reference:
              kind === "invariant" ? "docs/story.md#rule" : "docs/other.md",
          },
        ],
      };
    await writeFile(
      path.join(f.root, contractFiles[0]),
      JSON.stringify({ schema: 1, contracts: [c] }),
    );
    assert.equal((await resolve(f)).full, true);
  }
});
test("actual inventory recognizes registered authority references", async (t) => {
  const f = await fixture(t);
  for (const file of contractFiles)
    await copyFile(path.join(repository, file), path.join(f.root, file));
  assert.equal((await resolve(f)).full, false);
});
test("corrupt contracts reject", async (t) => {
  const f = await fixture(t);
  await writeFile(path.join(f.root, contractFiles[0]), "invalid");
  await assert.rejects(resolve(f));
});
test("caller hints cannot manufacture docs success", async (t) => {
  const f = await fixture(t);
  assert.equal((await resolve({ ...f, expectedFull: "true" })).full, true);
  for (const expectedFull of ["", "invalid"])
    await assert.rejects(resolve({ ...f, expectedFull }));
  for (const upstreamResult of ["failure", "cancelled", "skipped", ""]) {
    for (const expectedFull of ["auto", "true", "false", ""]) {
      await assert.rejects(
        resolve({ ...f, expectedFull, upstreamResult }),
        /Upstream scope did not succeed/,
      );
    }
  }
  f.env.GITHUB_EVENT_NAME = "push";
  await assert.rejects(resolve({ ...f, expectedFull: "false" }));
});
test("CLI publishes only after a valid decision", async (t) => {
  const f = await fixture(t);
  const payload = path.join(f.root, "event.json"),
    output = path.join(f.root, "output"),
    summary = path.join(f.root, "summary");
  await writeFile(payload, JSON.stringify(f.event));
  const env = {
    ...process.env,
    ...f.env,
    GITHUB_EVENT_PATH: payload,
    GITHUB_OUTPUT: output,
    GITHUB_STEP_SUMMARY: summary,
  };
  let result = spawnSync(
    process.execPath,
    [modulePath, "--expected-full", "false"],
    { cwd: f.root, env, encoding: "utf8" },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(await readFile(output, "utf8"), "full=false\nprofile=docs\n");
  assert.match(
    await readFile(summary, "utf8"),
    /N\/A.*product tests not executed/i,
  );
  await rm(output);
  for (const args of [
    ["--upstream-result", "failure"],
    ["--expected-full", "", "--upstream-result", "cancelled"],
  ]) {
    result = spawnSync(process.execPath, [modulePath, ...args], {
      cwd: f.root,
      env,
      encoding: "utf8",
    });
    assert.equal(result.status, 1);
    assert.ok(result.stderr.includes("Upstream scope did not succeed: " + args.at(-1)));
    await assert.rejects(readFile(output));
    assert.equal(result.stdout, "");
  }
});
test("raw parser rejects truncation, malformed and rename records", async () => {
  const { parseRawDiff, isProseChange } = await import("../ci/docs-scope.mjs");
  for (const value of [
    "broken",
    ":100644 100644 " + "a".repeat(40) + " " + "b".repeat(40) + " M\0",
    ":100644 100644 " + "a".repeat(40) + " " + "b".repeat(40) + " R100\0a\0b\0",
  ])
    assert.throws(() => parseRawDiff(value));
  for (const file of [
    "docs/../x.md",
    "docs//x.md",
    "/docs/x.md",
    "docs/.x/story.md",
    "docs/story.md\u007f",
  ])
    assert.equal(
      isProseChange({
        path: file,
        status: "M",
        oldMode: "100644",
        newMode: "100644",
      }),
      false,
    );
});
test("mixed prose and code delta requires full", async (t) => {
  const f = await fixture(t, async (root) => {
    await writeFile(path.join(root, "docs/story.md"), "new");
    await writeFile(path.join(root, "source.rs"), "code");
  });
  assert.equal((await resolve(f)).full, true);
});
test("missing parent object cannot grant docs scope", async (t) => {
  const f = await fixture(t);
  await rm(
    path.join(f.root, ".git/objects", f.head.slice(0, 2), f.head.slice(2)),
  );
  await assert.rejects(resolve(f));
});
test("invalid payload and failed Git execution reject", async (t) => {
  const f = await fixture(t);
  await assert.rejects(resolve({ ...f, event: {} }));
  await assert.rejects(
    resolve({
      ...f,
      root: path.join(f.root, "docs"),
      env: { ...f.env, GITHUB_SHA: "x" },
    }),
  );
  await assert.rejects(resolve({ ...f, root: tmpdir() }));
});
for (const guide of [
  "docs/updates.md",
  "docs/post-office-release.md",
  "docs/operations/troubleshooting-guide.md",
]) {
  test(`published input ${guide} selects full CI scope`, async (t) => {
    const f = await fixture(t, async (root) => {
      await mkdir(path.dirname(path.join(root, guide)), { recursive: true });
      await writeFile(path.join(root, guide), "changed");
    });
    for (const file of contractFiles)
      await copyFile(path.join(repository, file), path.join(f.root, file));
    assert.equal((await resolve(f)).full, true);
  });
}

test("fork PR retains full provider verification", async (t) => {
  const f = await fixture(t);
  f.event.pull_request.head.repo.full_name = "fork/repo";
  const d = await resolve(f);
  assert.equal(d.full, true);
  assert.match(d.reason, /provider/);
  assert.deepEqual(d.macos, { native: true, remaining: true });
  assert.equal(d.draftProse, undefined);
  f.event.pull_request.draft = true;
  const draft = await resolve(f);
  assert.equal(draft.draftProse, true);
  assert.equal(draft.full, true);
  await assert.rejects(resolve({ ...f, expectedFull: "false" }));
  f.event.pull_request.draft = false;
  assert.deepEqual(await resolve(f), d);
});
test("missing head repository rejects", async (t) => {
  const f = await fixture(t);
  delete f.event.pull_request.head.repo;
  await assert.rejects(resolve(f));
});
test("normal added README and nested prose qualify", async (t) => {
  for (const file of ["README.md", "examples/demo/README.md", "docs/nested/intro.md"]) {
    const f = await fixture(t, async (root) => {
      await mkdir(path.dirname(path.join(root, file)), { recursive: true });
      await writeFile(path.join(root, file), "prose");
    });
    assert.equal((await resolve(f)).full, false);
  }
});
test("unsafe false hint and malformed payload publish no scope output", async (t) => {
  const f = await fixture(t, async (root) =>
    writeFile(path.join(root, "code.rs"), "code"),
  );
  const payload = path.join(f.root, "event.json"),
    output = path.join(f.root, "output");
  await writeFile(payload, JSON.stringify(f.event));
  const env = {
    ...process.env,
    ...f.env,
    GITHUB_EVENT_PATH: payload,
    GITHUB_OUTPUT: output,
    GITHUB_STEP_SUMMARY: "",
  };
  for (const args of [
    ["--expected-full", "false"],
    ["--expected-full", ""],
  ]) {
    const result = spawnSync(process.execPath, [modulePath, ...args], {
      cwd: f.root,
      env,
      encoding: "utf8",
    });
    assert.notEqual(result.status, 0);
    assert.equal(result.stdout, "");
    await assert.rejects(readFile(output));
  }
  await writeFile(payload, "{");
  const result = spawnSync(process.execPath, [modulePath], {
    cwd: f.root,
    env,
    encoding: "utf8",
  });
  assert.notEqual(result.status, 0);
  await assert.rejects(readFile(output));
});

for (const depth of [1, 2])
  test(`real shallow clone depth ${depth} requires only available merge parents`, async (t) => {
    const f = await fixture(t);
    const directory = await mkdtemp(path.join(tmpdir(), "docs-scope-clone-"));
    t.after(() => rm(directory, { recursive: true, force: true }));
    const root = path.join(directory, "clone");
    git(
      directory,
      "clone",
      "--quiet",
      "--no-local",
      `--depth=${depth}`,
      pathToFileURL(f.root).href,
      root,
    );
    assert.equal(git(root, "rev-parse", "--is-shallow-repository"), "true");
    if (depth === 1) await assert.rejects(resolve({ ...f, root }));
    else {
      for (const commit of [f.source, f.event.pull_request.base.sha, f.head])
        git(root, "cat-file", "-e", `${commit}^{commit}`);
      assert.equal((await resolve({ ...f, root })).full, false);
    }
  });

for (const directory of ["tools/help", "frontend"]) {
  for (const mutation of [
    "valid",
    "script",
    "mixed",
    "lock",
    "human",
    "fork",
    "main",
    "delete",
    "native",
    "native-lock",
    "lock-only",
  ]) {
    test(`dependency scope ${directory}: ${mutation}`, async (t) => {
      const f = await fixture(t, async (root) => {
        const file = path.join(root, directory, "package.json");
        const manifest = JSON.parse(await readFile(file, "utf8"));
        manifest.dependencies.zod = "4.6.7";
        if (mutation === "script") manifest.scripts.test = "other";
        if (mutation === "native")
          manifest.dependencies["@tauri-apps/api"] = "^2.0.0";
        if (mutation !== "lock-only")
          await writeFile(file, JSON.stringify(manifest));
        if (mutation === "delete") await rm(file);
        if (mutation === "mixed")
          await writeFile(path.join(root, "source.rs"), "changed");
        const lock = {
          lockfileVersion: 3,
          packages: { "": mutation === "lock" ? {} : manifest },
        };
        if (mutation === "native-lock")
          lock.packages["node_modules/@tauri-apps/api"] = { version: "2.0.0" };
        await writeFile(
          path.join(root, directory, "package-lock.json"),
          JSON.stringify(lock),
        );
      });
      f.event.pull_request.base.ref = mutation === "main" ? "main" : "dev";
      f.event.pull_request.user = {
        login: mutation === "human" ? "human" : "dependabot[bot]",
        type: "Bot",
      };
      if (mutation === "fork")
        f.event.pull_request.head.repo.full_name = "fork/repo";
      const d = await resolve(f);
      assert.equal(d.full, mutation !== "valid");
      assert.equal(
        d.profile,
        mutation === "valid"
          ? directory === "frontend"
            ? "frontend"
            : "help"
          : "full",
      );
      if (mutation === "valid") {
        assert.equal(
          (await resolve({ ...f, expectedFull: "false" })).profile,
          d.profile,
        );
        assert.equal(
          (await resolve({ ...f, expectedFull: "true" })).full,
          true,
        );
      }
    });
  }
}

test("only a regular scanner config edit on a same-repository main PR is scoped", async (t) => {
  const edit = (root) =>
    writeFile(path.join(root, ".gitleaks.toml"), "updated");
  const f = await fixture(t, edit);
  assert.equal((await resolve(f)).profile, "gitleaks");
  f.event.pull_request.head.repo.full_name = "fork/repo";
  assert.equal((await resolve(f)).full, true);
  const mixed = await fixture(t, async (root) => {
    await edit(root);
    await writeFile(path.join(root, "app.rs"), "fn main() {}");
  });
  assert.equal((await resolve(mixed)).full, true);
});

async function versionFixture(t, mutate, increment = 1) {
  const { prepareVersion, readVersion } = await import("../release/version.mjs");
  const { rustPackages } = await import("../pr-platform/rust-packages.mjs");
  return fixture(t, async root => {
    const [major, minor, patch] = readVersion(root).split(".").map(Number);
    prepareVersion([major, minor, patch + increment].join("."), root);
    await mutate?.(root);
  }, async root => {
    for (const file of [
      "Cargo.toml", "Cargo.lock", "fuzz/Cargo.lock", "package.json", "package-lock.json",
      "frontend/package.json", "frontend/package-lock.json", "src-tauri/tauri.conf.json",
      ...rustPackages.map(pkg => `${pkg.directory}/Cargo.toml`),
    ]) {
      await mkdir(path.dirname(path.join(root, file)), { recursive: true });
      await copyFile(path.join(repository, file), path.join(root, file));
    }
    // Normalize formatting before the baseline commit, including Tauri JSON.
    prepareVersion(readVersion(root), root);
  });
}

test("only the exact generated next patch admits version-only PR acceptance", async t => {
  const f = await versionFixture(t);
  const decision = await resolve(f);
  assert.equal(decision.profile, "version-only");
  assert.equal(decision.full, false);
  assert.equal((await resolve({ ...f, expectedFull: "false" })).profile, "version-only");
  assert.equal((await resolve({ ...f, expectedFull: "true" })).full, true);
  assert.equal((await resolve({ ...f, env: { GITHUB_EVENT_NAME: "push" } })).full, true);
  f.event.pull_request.base.ref = "dev";
  assert.equal((await resolve(f)).full, true);
  f.event.pull_request.base.ref = "main";
  f.event.pull_request.head.repo.full_name = "other/repo";
  assert.equal((await resolve(f)).full, true);
});

test("version scope rejects mixed changes, lock drift, scripts, features and larger bumps", async t => {
  const append = (file, text) => async root => {
    const target = path.join(root, file);
    await writeFile(target, (await readFile(target, "utf8")) + text);
  };
  for (const mutate of [
    append("Cargo.toml", '\n[profile.test.package.example]\nopt-level = 1\n'),
    append("Cargo.lock", '\n[[package]]\nname = "extra"\nversion = "1.0.0"\n'),
    append("fuzz/Cargo.lock", '\n[[package]]\nname = "extra"\nversion = "1.0.0"\n'),
    append("package-lock.json", " "),
    async root => {
      const file = path.join(root, "package.json");
      const value = JSON.parse(await readFile(file, "utf8"));
      value.scripts.postinstall = "echo mixed";
      await writeFile(file, JSON.stringify(value, null, 2) + "\n");
    },
    root => writeFile(path.join(root, "docs/story.md"), "mixed"),
    root => git(root, "restore", "--source=HEAD", "Cargo.lock"),
    root => git(root, "restore", "--source=HEAD", "fuzz/Cargo.lock"),
    root => {
      git(root, "config", "core.filemode", "false");
      git(root, "update-index", "--chmod=+x", "Cargo.toml");
    },
  ]) {
    const f = await versionFixture(t, mutate);
    assert.equal((await resolve(f)).full, true);
    await assert.rejects(resolve({ ...f, expectedFull: "false" }), /independent classification/);
  }
  assert.equal((await resolve(await versionFixture(t, undefined, 2))).full, true);
});

test("main reuse requires an exact one-parent generated patch at the checkout", async t => {
  const { developmentPush } = await import("../ci/docs-scope.mjs");
  const f = await versionFixture(t);
  const { root, head, base, source } = f;
  assert.equal(await developmentPush(f.event.pull_request.base.sha, source, root), false);
  git(root, "checkout", "-q", "--detach", head);
  assert.equal(await developmentPush(base, head, root), true);
  assert.equal(await developmentPush(source, head, root), false);
  assert.equal(await developmentPush(base, source, root), false);
  await writeFile(path.join(root, "extra.rs"), "fn main() {}");
  git(root, "add", "extra.rs");
  git(root, "commit", "--amend", "--no-edit", "-q");
  assert.equal(await developmentPush(base, git(root, "rev-parse", "HEAD"), root), false);
});

test("initial classification rejects whitespace errors before admitting expensive work", async t => {
  const f = await fixture(t, root => writeFile(path.join(root, "README.md"), "accidental whitespace  \n"));
  const payload = path.join(f.root, "event.json");
  const output = path.join(f.root, "output");
  for (const repo of ["owner/repo", "outside/fork"]) {
    f.event.pull_request.head.repo.full_name = repo;
    await writeFile(payload, JSON.stringify(f.event));
    const result = spawnSync(process.execPath, [modulePath, "--expected-full", "auto"], {
      cwd: f.root, encoding: "utf8", env: { ...process.env, ...f.env, GITHUB_EVENT_PATH: payload, GITHUB_OUTPUT: output },
    });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /whitespace/u);
    assert.doesNotMatch(result.stderr, /accidental/u);
    await assert.rejects(readFile(output));
  }
});

test("the merge queue binds the checked-out head and always requires complete verification", async t => {
  const { root, source, event, env } = await fixture(t);
  env.GITHUB_EVENT_NAME = "merge_group";
  env.GITHUB_REF = "refs/heads/gh-readonly-queue/main/pr-1-example";
  const group = { head_sha: source, head_ref: env.GITHUB_REF, base_sha: event.pull_request.base.sha, base_ref: "refs/heads/main" };
  const options = { root, env, event: { repository: event.repository, merge_group: group } };
  const decision = await resolve(options);
  assert.equal(decision.full, true);
  assert.equal(decision.source, source);
  await assert.rejects(resolve({ ...options, expectedFull: "false" }));
  for (const patch of [{ head_sha: group.base_sha }, { head_ref: "refs/heads/fake" }, { base_sha: "" }, { base_sha: source }, { base_ref: undefined }, { base_ref: group.head_ref }])
    await assert.rejects(resolve({ ...options, event: { ...options.event, merge_group: { ...group, ...patch } } }));
  await assert.rejects(resolve({ ...options, event: { ...options.event, repository: { full_name: "outside/fork" } } }));
  await assert.rejects(resolve({ ...options, env: { ...env, GITHUB_SHA: group.base_sha },
    event: { ...options.event, merge_group: { ...group, head_sha: group.base_sha, base_sha: event.pull_request.head.sha } } }));
});

test("macOS admission consumes the verified Git inventory and retains every required lane", async () => {
  const { macosWork } = await import("../ci/docs-scope.mjs");
  const all = { native: true, remaining: true };
  for (const files of [[], ["unknown\npath"], ["crates/core/src/lib.rs"], ["Cargo.lock"], [".cargo/config.toml"],
    [".github/workflows/ci.yml"], [".github/actions/ci-scope/action.yml"], ["scripts/ci/pr-capacity.mjs"],
    ["scripts/ci/docs-scope.mjs"], ["scripts/ci/windows-coverage.mjs"], ["scripts/diagnostics/ci-latency.test.mjs"]]) {
    assert.deepEqual(macosWork(files, true), all, files.join(", "));
  }
  for (const changed of ["src-tauri/src/lib.rs", ".github/workflows/e2e-ui.yml", "scripts/ci/verified-rust-coverage.mjs"])
    assert.deepEqual(macosWork([changed], true), { native: true, remaining: false });
  assert.deepEqual(macosWork(["frontend/src/main.tsx"], true), { native: false, remaining: false });
  assert.deepEqual(macosWork(["frontend/src/main.tsx"], false), all);
});

test("switching a draft to ready cannot turn quick feedback into protected acceptance", async t => {
  const f = await fixture(t, root => writeFile(path.join(root, "code.rs"), "fn main() {}\n"));
  const payload = path.join(f.root, "event.json");
  const summary = path.join(f.root, "summary");
  const output = path.join(f.root, "output");
  for (const draft of [true, false]) {
    f.event.pull_request.draft = draft;
    await writeFile(payload, JSON.stringify(f.event));
    await writeFile(summary, "");
    await writeFile(output, "");
    const result = spawnSync(process.execPath, [modulePath, "--expected-full", "auto"], {
      cwd: f.root, encoding: "utf8", env: { ...process.env, ...f.env,
        GITHUB_EVENT_PATH: payload, GITHUB_OUTPUT: output, GITHUB_STEP_SUMMARY: summary },
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(await readFile(output, "utf8"), "full=true\nprofile=full\nmacos_required=false\nmacos_remaining_required=false\n" + (draft ? "" : "native_profile=native\nmacos_inline=false\n"));
    assert.equal((await readFile(summary, "utf8")).includes("Draft feedback only"), draft);
  }
});

test("only exact, same-repository UI source deltas can omit Windows workspace execution", async t => {
  const f = await fixture(t, async root => {
    await mkdir(path.join(root, "frontend/src"));
    await writeFile(path.join(root, "frontend/src/App.tsx"), "export const value = 1;\n");
  });
  assert.equal((await resolve(f)).nativeProfile, "web");
  assert.equal((await resolve(f)).full, true);
  const scoped = () => resolve({ ...f, expectedFull: "windows-web" });
  assert.equal((await scoped()).full, false);
  f.event.pull_request.head.repo.full_name = "outside/fork";
  assert.equal((await resolve(f)).nativeProfile, "native");
  await assert.rejects(scoped(), /Windows web-only/);
  f.event.pull_request.head.repo.full_name = "owner/repo";
  f.event.pull_request.base.ref = "dev";
  await assert.rejects(scoped(), /Windows web-only/);
  f.event.pull_request.base.ref = "main";
  f.event.pull_request.draft = true;
  await assert.rejects(scoped(), /Windows web-only/);
  for (const file of ["frontend/src/assets/default-icons/icon.png", "frontend/src/assets/default-icons/icons.ts", "src-tauri/src/tray.rs", "crates/core/src/lib.rs", "Cargo.lock"]) {
    const other = await gitEntryFixture(t, file);
    assert.equal((await resolve(other)).nativeProfile, "native");
    assert.equal((await resolve(other)).macos.native, true);
    await assert.rejects(resolve({ ...other, expectedFull: "windows-web" }), /Windows web-only/);
  }
  await assert.rejects(resolve({ env: { GITHUB_EVENT_NAME: "push" }, expectedFull: "windows-web" }), /Windows web-only/);
});

test("full workspace runs schedule one native Mac and independently recheck the execution obligation", async t => {
  const f = await gitEntryFixture(t, "crates/mesh-talk-core/src/lib.rs");
  const payload = path.join(f.root, "event.json");
  const output = path.join(f.root, "output");
  for (const repo of ["owner/repo", "outside/fork"]) {
    f.event.pull_request.head.repo.full_name = repo;
    await writeFile(payload, JSON.stringify(f.event));
    for (const mode of ["auto", "true"]) {
      await writeFile(output, "");
      const result = spawnSync(process.execPath, [modulePath, "--expected-full", mode], { cwd: f.root,
        encoding: "utf8", env: { ...process.env, ...f.env, GITHUB_EVENT_PATH: payload, GITHUB_OUTPUT: output } });
      assert.equal(result.status, 0, result.stderr);
      const receipt = await readFile(output, "utf8");
      assert.equal(receipt.includes("native_profile=native\n"), true);
      assert.equal(receipt.includes("macos_inline=true\n"), true);
      if (mode === "auto") assert.ok(receipt.includes("macos_required=true\nmacos_remaining_required=false\n"));
    }
  }
});

test("main and scheduled jobs require both native cohorts on the same Mac", async t => {
  const dir = await mkdtemp(path.join(tmpdir(), "native-scope-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const event of ["push", "schedule", "workflow_dispatch"]) {
    const output = path.join(dir, event);
    const result = spawnSync(process.execPath, [modulePath, "--expected-full", "auto"], {
      cwd: dir, encoding: "utf8", env: { ...process.env, GITHUB_EVENT_NAME: event, GITHUB_OUTPUT: output },
    });
    assert.equal(result.status, 0, result.stderr);
    const values = await readFile(output, "utf8");
    for (const entry of ["native_profile=native", "macos_inline=true", "macos_required=true", "macos_remaining_required=false"])
      assert.ok(values.split("\n").includes(entry), event + " " + values);
  }
});
