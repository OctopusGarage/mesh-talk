// Offline editorial previews only. Never write the publisher's release_notes.md.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { releaseHighlights, renderReleaseNotes } from "./render-notes.mjs";
import { readStableVersion } from "./version.mjs";

const sections = [
  "Before you update",
  "What's new",
  "Improvements",
  "Fixes",
  "Known issues",
];

export function checkReleaseCopy(body) {
  // The About panel receives a maximum of 1,200 Unicode scalar values.
  assert.ok(
    [...body].length <= 1200,
    "Keep the reviewed update summary within 1,200 characters",
  );
  assert.doesNotMatch(
    body,
    /[<>|]|:\/\/|\]\(/,
    "Keep links and tables in the shared template",
  );
  let previous = -1;
  let bullets = 0;
  for (const line of body.split("\n")) {
    if (!line.trim()) continue;
    if (line.startsWith("### ")) {
      const index = sections.indexOf(line.slice(4).trim());
      assert.ok(
        index > previous,
        `Unexpected, repeated or misplaced heading: ${line}`,
      );
      assert.ok(previous < 0 || bullets, "Empty release category");
      previous = index;
      bullets = 0;
      continue;
    }
    assert.ok(previous >= 0, "Start with a release category");
    assert.doesNotMatch(
      line,
      /__[A-Z_]+__|^\s*(?:```|~~~|#)/i,
      "Use plain Markdown bullets",
    );
    if (/^- \S/.test(line)) bullets++;
    else
      assert.ok(
        bullets && /^  \S/.test(line),
        "Use a bullet or two-space continuation",
      );
  }
  assert.ok(bullets, "Empty release category");
}

export function previewNotes(template, changelog, version, historical = false) {
  const copy = releaseHighlights(changelog, version);
  if (!historical) checkReleaseCopy(copy);
  const common = {
    repository: "OctopusGarage/mesh-talk",
    sha: "0".repeat(40),
    runId: "1",
    runAttempt: "1",
    changelog,
  };
  const nightly = {
    ...common,
    nightly: true,
    tag: `v${version}-nightly.1.1`,
    ref: "refs/heads/main",
  };
  return {
    "changes.md": copy,
    "stable.md": renderReleaseNotes(template, {
      ...common,
      tag: `v${version}`,
      ref: `refs/tags/v${version}`,
    }),
    ...(version.split(".").length === 4
      ? {}
      : {
          "nightly.md": renderReleaseNotes(template, nightly),
          "nightly-empty.md": renderReleaseNotes(template, {
            ...nightly,
            changelog: "",
          }),
        }),
  };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const args = process.argv.slice(2);
  assert.ok(
    !args.length || (args.length === 2 && args[0] === "--historical"),
    "Usage: node scripts/release/preview-notes.mjs [--historical VERSION]",
  );
  const version = args[1] ?? readStableVersion();
  const previews = previewNotes(
    readFileSync(".github/release-notes.md", "utf8"),
    readFileSync("CHANGELOG.md", "utf8"),
    version,
    Boolean(args.length),
  );
  mkdirSync("target/release-copy", { recursive: true });
  for (const [name, text] of Object.entries(previews)) {
    writeFileSync(
      `target/release-copy/${name}`,
      name === "changes.md"
        ? text
        : `> **Editorial preview only.** Build identifiers are simulated. Do not install from this preview.\n\n${text}`,
    );
  }
  console.log(
    `Rendered ${version} in target/release-copy/ with simulated build identity.`,
  );
}
