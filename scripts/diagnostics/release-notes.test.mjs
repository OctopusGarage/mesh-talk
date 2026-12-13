import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import {
  releaseHighlights,
  renderReleaseNotes,
} from "../release/render-notes.mjs";
import { checkReleaseCopy, previewNotes } from "../release/preview-notes.mjs";
import { readVersion } from "../release/version.mjs";

const template = readFileSync(
  new URL("../../.github/release-notes.md", import.meta.url),
  "utf8",
);
const changelog =
  "# Changelog\n\n## 0.1.6\n\n- Curated release benefit.\n\n## 0.1.5\n\n- Older benefit.\n";
const source = {
  repository: "OctopusGarage/mesh-talk",
  sha: "a".repeat(40),
  runId: "123",
  runAttempt: "2",
};

for (const nightly of [false, true]) {
  test(`${nightly ? "Nightly" : "Stable"} notes bind verification to the actual build source`, () => {
    const tag = nightly ? "v0.1.6-nightly.123.2" : "v0.1.6";
    const ref = nightly ? "refs/heads/main" : `refs/tags/${tag}`;
    const notes = renderReleaseNotes(template, {
      ...source,
      tag,
      ref,
      nightly,
      changelog,
    });
    const prompt = notes.match(
      /^<summary>Install or update with AI<\/summary>\n\n[^\n]+\n\n```text\n([\s\S]*?)\n```$/m,
    )?.[1];
    const range = notes.split(/<!-- mesh-talk:changes:(?:start|end) -->/);
    assert.equal(range.length, 3);
    assert.equal(range[1].trim(), "- Curated release benefit.");
    assert.ok(prompt, "include a copyable installation prompt");
    assert.ok(prompt.includes(`Install Mesh-Talk ${tag} on this computer`));
    assert.ok(prompt.split("\n").includes(`https://github.com/${source.repository}/releases/tag/${tag}`));
    const firstRun = notes.split("<summary>First launch on macOS or Windows</summary>")[1]?.split("</details>")[0];
    assert.ok(firstRun, "include first-run guidance in the rendered release");
    assert.match(firstRun, /Verifying your download[\s\S]*Open Anyway/);
    assert.ok(firstRun.includes("/usr/bin/xattr -dr com.apple.quarantine /Applications/mesh-talk.app\n"));
    assert.match(firstRun, /SmartScreen[\s\S]*More info[\s\S]*Run anyway/);
    assert.ok(notes.includes("chmod +x *.AppImage"));
    assert.match(notes, /mesh-talk_v0\.1\.6/);
    const downloads = notes.split(`### Download Mesh-Talk \`${tag}\`\n`)[1].split("**Updating?**")[0];
    assert.equal(downloads.match(/^\| \*\*/gm)?.length, 3);
    assert.equal(downloads.match(/\.zip\)/g)?.length, 6);
    assert.equal(notes.match(/<details>/g)?.length, 4);
    assert.equal(notes.match(/<\/details>/g)?.length, 4);
    const blocks = [...notes.matchAll(/<details>\n<summary>(.+?)<\/summary>\n([\s\S]*?)<\/details>/g)];
    assert.deepEqual(blocks.map((block) => block[1]), [
      "Verifying your download",
      "First launch on macOS or Windows",
      "Install or update with AI",
      "Host a post office for offline delivery",
    ]);
    assert.match(blocks[0][2], /cosign verify-blob[\s\S]*gh attestation verify[\s\S]*SHA256SUMS/);
    assert.match(prompt, /Stop if any check fails/);
    assert.match(prompt, /Ask before downgrading/);
    assert.equal(blocks[3][2].match(/\.zip\)/g)?.length, 6);
    const positions = ["### Download Mesh-Talk", "**Updating?**", "Curated release benefit", "### Install and get started", "<details>", "[User guide]"].map((part) => notes.indexOf(part));
    assert.ok(positions.every((pos, i) => pos >= 0 && (!i || pos > positions[i - 1])));
    const base = `https://github.com/${source.repository}/releases/download/${tag}`;
    for (const platform of ["macos_arm64", "macos_x86_64", "windows_x86_64", "windows_arm64", "linux_x86_64", "linux_aarch64"]) {
      assert.ok(downloads.includes(`](${base}/mesh-talk_${tag}_${platform}.zip)`), platform);
      assert.ok(blocks[3][2].includes(`](${base}/mesh-talk-post-office_${tag}_${platform}.zip)`), `relay ${platform}`);
    }
    assert.doesNotMatch(downloads, /from \*\*Assets\*\*|mesh-talk-update|mesh-talk-patch/);
    assert.ok(
      notes.includes(
        `--certificate-identity 'https://github.com/${source.repository}/.github/workflows/release.yml@${ref}'`,
      ),
    );
    assert.ok(
      notes.includes(`--source-ref '${ref}' --source-digest '${source.sha}'`),
    );
    assert.ok(
      notes.includes(
        `--signer-workflow '${source.repository}/.github/workflows/release.yml'`,
      ),
    );
    assert.ok(notes.includes("--deny-self-hosted-runners"));
    assert.doesNotMatch(
      notes,
      /identity-regexp|from tag|__[A-Z_]+__|STABLE_ONLY/,
    );
    if (nightly) {
      assert.match(notes, /^> \*\*Nightly preview — experimental\*\*/);
      assert.ok(notes.includes(source.sha));
      assert.ok(notes.includes("actions/runs/123/attempts/2"));
      assert.doesNotMatch(notes, /ghcr\.io|verified Linux container image/);
    } else {
      assert.match(
        notes,
        /ghcr\.io\/octopusgarage\/mesh-talk-post-office:v0\.1\.6/,
      );
      assert.match(notes, /same verified Linux binaries/);
      assert.doesNotMatch(notes, /Nightly preview/);
    }
  });
}

test("notes reject publication/source mode mismatches and unsafe identities", () => {
  const nightly = {
    ...source,
    tag: "v0.1.6-nightly.123.2",
    ref: "refs/heads/main",
    nightly: true,
  };
  for (const change of [
    { ref: "refs/heads/dev" },
    { sha: "main" },
    { runId: "124" },
    { runAttempt: "3" },
    { repository: "owner/repo'" },
    { nightly: false },
  ]) {
    assert.throws(() =>
      renderReleaseNotes(template, { ...nightly, ...change }),
    );
  }
  assert.throws(() =>
    renderReleaseNotes(template, {
      ...source,
      tag: "v0.1.6",
      ref: "refs/heads/main",
      nightly: false,
    }),
  );
});

test("the workflow renderer writes notes from the GitHub build identity", (t) => {
  const root = mkdtempSync(join(tmpdir(), "mesh-release-notes-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, ".github"));
  writeFileSync(join(root, ".github/release-notes.md"), template);
  writeFileSync(join(root, "CHANGELOG.md"), changelog);
  execFileSync(
    process.execPath,
    [fileURLToPath(new URL("../release/render-notes.mjs", import.meta.url))],
    {
      cwd: root,
      env: {
        ...process.env,
        ARTIFACT_TAG: "v0.1.6-nightly.123.2",
        SOURCE_REPO: source.repository,
        SOURCE_REF: "refs/heads/main",
        SOURCE_SHA: source.sha,
        GITHUB_RUN_ID: source.runId,
        GITHUB_RUN_ATTEMPT: source.runAttempt,
        RELEASE_NIGHTLY: "true",
      },
    },
  );
  assert.match(
    readFileSync(join(root, "release_notes.md"), "utf8"),
    /Curated release benefit/,
  );
  const workflow = readFileSync(
    new URL("../../.github/workflows/release.yml", import.meta.url),
    "utf8",
  );
  assert.match(
    workflow,
    /name: Prepare release notes[\s\S]*?run: node scripts\/release\/render-notes\.mjs/,
  );
});

test("highlights select only the exact simple or linked version section", () => {
  const body =
    "### Features\n\n- Keep drafts after restarting.\n\n### Fixes\n\n- Recover interrupted sends.";
  for (const heading of [
    "## 0.4.5",
    "## [0.4.5](https://example.com/v0.4.5) (2026-10-24)",
  ]) {
    const text = `# Changelog\n\n## 0.4.50\n\n- Future notes.\n\n${heading}\n\n${body}\n\n## 0.4.4\n\n- Historical notes.`;
    assert.equal(releaseHighlights(text, "0.4.5"), body);
  }
});

test("highlights reject invalid numeric versions and missing, duplicate or empty sections", () => {
  for (const version of [
    "v0.4.5",
    "0.04.5",
    "0.4.5-nightly.1.1",
    "0.4.5\n",
    "9007199254740992.0.0",
  ]) {
    assert.throws(
      () => releaseHighlights("## 0.4.5\n- Valid.", version),
      /version/,
    );
  }
  for (const text of [
    "## 0.4.50\n- Other.",
    "## 0.4.5-nightly.1.1\n- Preview.",
    "### 0.4.5\n- Nested.",
  ]) {
    assert.throws(() => releaseHighlights(text, "0.4.5"), /missing/i);
    assert.equal(releaseHighlights(text, "0.4.5", { required: false }), "");
  }
  for (const text of [
    "## 0.4.5\n\n## 0.4.4\n- Older.",
    "## 0.4.5\n<!-- TODO -->",
    "## 0.4.5\n<!-- hidden without a closing delimiter",
    "## 0.4.5\n <!-- one --> \n <!-- two -->",
    "## 0.4.5\n- One.\n## [0.4.5](https://example.com)\n- Two.",
  ]) {
    for (const required of [true, false])
      assert.throws(
        () => releaseHighlights(text, "0.4.5", { required }),
        /empty|duplicate/i,
      );
  }
});

test("version-looking headings inside fenced code do not select or bound sections", () => {
  const body =
    "- Real benefit.\n\n```markdown\n## 0.4.4\nExample only.\n```\n\n~~~markdown\n## 0.4.5\nExample only.\n~~~";
  assert.equal(
    releaseHighlights(`## 0.4.5\n\n${body}\n\n## 0.4.4\n- Older.`, "0.4.5"),
    body,
  );
  assert.throws(
    () => releaseHighlights("```markdown\n## 0.4.5\n- Fake.\n```", "0.4.5"),
    /missing/i,
  );
});

test("Stable notes require curated highlights while Nightly never borrows another version", () => {
  const stable = { ...source, tag: "v0.1.6", ref: "refs/tags/v0.1.6" };
  assert.throws(
    () =>
      renderReleaseNotes(template, {
        ...stable,
        changelog: "## 0.1.5\n- Stale.",
      }),
    /missing/i,
  );
  const notes = renderReleaseNotes(template, { ...stable, changelog });
  assert.match(notes, /- Curated release benefit/);
  assert.doesNotMatch(
    notes,
    /Older benefit|Open the exact message selected in search/,
  );
  const nightly = renderReleaseNotes(template, {
    ...source,
    tag: "v0.1.7-nightly.123.2",
    ref: "refs/heads/main",
    nightly: true,
    changelog,
  });
  assert.doesNotMatch(
    nightly,
    /Release highlights|Curated release benefit|Older benefit/,
  );
  assert.match(nightly, /Verifying your download/);
});

test("template controls cannot be supplied by curated text and unknown tokens still fail", () => {
  const options = {
    ...source,
    tag: "v0.1.6",
    ref: "refs/tags/v0.1.6",
    changelog:
      "## 0.1.6\n- Literal __TAG__, $& and <!-- STABLE_ONLY_START --> examples.",
  };
  const notes = renderReleaseNotes(template, options);
  assert.ok(
    notes.includes(
      "Literal __TAG__, $& and <!-- STABLE_ONLY_START --> examples.",
    ),
  );
  assert.throws(
    () => renderReleaseNotes(`${template}\n__UNKNOWN_TOKEN__`, options),
    /unknown release notes placeholder/,
  );
});

test("curated category headings are the release structure without an extra generated wrapper", () => {
  const body =
    "### Added\n\n- Keep drafts.\n\n### Fixed\n\n- Recover transient failures.";
  const notes = renderReleaseNotes(template, {
    ...source,
    tag: "v0.1.6",
    ref: "refs/tags/v0.1.6",
    changelog: `## 0.1.6\n\n${body}`,
  });
  assert.ok(notes.includes(body));
  assert.doesNotMatch(notes, /### Release highlights/);
  assert.match(notes, /### Download Mesh-Talk/);
});

test("the current Cargo target uses the editorial contract when notes exist", () => {
  const copy = releaseHighlights(readFileSync(new URL("../../CHANGELOG.md", import.meta.url), "utf8"), readVersion(fileURLToPath(new URL("../../", import.meta.url))), { required: false });
  if (copy) checkReleaseCopy(copy);
});

test("offline previews preserve curated changes and allow fixes-only releases", () => {
  const body = "### Fixes\n\n- Retrying a message leaves one copy\n  in the conversation.";
  const input = `## 0.1.6\n\n${body}\n\n## 0.1.5\n\n- Earlier release.`;
  const previews = previewNotes(template, input, "0.1.6");
  assert.deepEqual(previews, previewNotes(template, input, "0.1.6"));
  assert.equal(previews["changes.md"], body);
  for (const key of ["stable.md", "nightly.md"]) {
    assert.ok(previews[key].includes(body));
    assert.doesNotMatch(previews[key], /Earlier release/);
  }
  assert.doesNotMatch(previews["nightly-empty.md"], /Retrying|Earlier release|### Fixes/);
  assert.throws(() => previewNotes(template, input, "0.1.7"), /missing/);
  assert.throws(() => previewNotes(template, input, "0.1.5"), /category/);
  assert.equal(previewNotes(template, input, "0.1.5", true)["changes.md"], "- Earlier release.");
});

test("release copy rejects format drift, duplicate categories and template controls", () => {
  checkReleaseCopy(["Before you update", "What's new", "Improvements", "Fixes", "Known issues"].map((title) => `### ${title}\n\n- Reviewed change.`).join("\n\n"));
  for (const body of [
    "### Misc\n- Update.",
    "### Fixes\n### Known issues\n- Update.",
    "### Fixes\n- One.\n### Fixes\n- Two.",
    "### Fixes\n- One.\n### Improvements\n- Two.",
    "### Fixes\n- One.\n### Known issues",
    "### Fixes\nUnstructured prose",
    "### Fixes\n- <details>",
    "### Fixes\n- __TAG__",
    "### Fixes\n- [Visit](https://example.com)",
    "### Fixes\n- | Installer |",
    "### Fixes\n- " + "好".repeat(1200),
  ]) assert.throws(() => checkReleaseCopy(body));
});
