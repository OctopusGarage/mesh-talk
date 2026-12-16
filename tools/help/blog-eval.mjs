// Review an article against the evidence it cited, even after the code moves.
import { execFileSync, spawnSync } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join, relative } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { readPosts } from "./blog-posts.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
export async function reviewCase(post, scratch) {
  const { slug, title, kind, date, revision, evidence } = post;
  const context_files = [];
  for (const file of evidence) {
    const snapshot = join(scratch, revision, file);
    await mkdir(join(snapshot, ".."), { recursive: true });
    const bytes = execFileSync("git", ["show", revision + ":" + file], {
      cwd: root,
      maxBuffer: 8 * 1024 * 1024,
    });
    await writeFile(snapshot, bytes);
    context_files.push(relative(root, snapshot));
  }
  return {
    id: "MT-BLOG-" + slug.toUpperCase(),
    name: title,
    subject_file: "tools/help/posts/" + slug + ".md",
    context_files,
    min_score: 0.9,
    scenario: `Review this ${kind} as published on ${date}. ${revision ? "Evidence revision " + revision : "No implementation snapshot is claimed."}`,
    rubric: [
      "Identify the central claim and try a counterexample. Check timelines, assumptions, alternatives and the limits of the evidence.",
      "Judge a proposal by its problem, trade-offs and a way to disprove it. Judge research by method and uncertainty, and essays by reasoning and insight. No implementation is required for these genres.",
      "For claims of shipped behavior, trace prerequisites and outcomes against dated evidence. Distinguish a test assertion from an observed result and a hypothetical design from a commitment.",
    ],
  };
}

async function main(slugs) {
  const posts = await readPosts();
  for (const slug of slugs)
    if (!posts.some((p) => p.slug === slug))
      throw Error("Unknown blog post: " + slug);
  const tmp = join(root, "tmp");
  await mkdir(tmp, { recursive: true });
  const scratch = await mkdtemp(join(tmp, "blog-review-"));
  try {
    const cases = [];
    for (const post of posts)
      if (!slugs.length || slugs.includes(post.slug))
        cases.push(await reviewCase(post, scratch));
    const suite = join(scratch, "suite.json");
    await writeFile(
      suite,
      JSON.stringify({
        name: "mesh-talk-blog",
        version: 1,
        evaluator_prompt: "docs/evals/prompts/blog-review.md",
        cases,
      }),
    );
    const report =
      "tmp/blog-review-" +
      (slugs.length === 1 ? slugs[0] : "collection") +
      ".json";
    const result = spawnSync(
      process.execPath,
      ["scripts/ai-eval.mjs", "--suite", suite, "--report", report],
      { cwd: root, stdio: "inherit" },
    );
    if (result.error) throw result.error;
    process.exitCode = result.status ?? 1;
  } finally {
    await rm(scratch, { recursive: true, force: true });
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  await main(process.argv.slice(2));
