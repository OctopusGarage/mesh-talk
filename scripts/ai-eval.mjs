#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { delimiter, dirname, isAbsolute, join, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const DEFAULT_SUITE = "docs/evals/ai-eval-suite.json";
const DEFAULT_REPORT = "target/ai-eval/report.json";

function parseArgs(argv) {
  const args = {
    suite: DEFAULT_SUITE,
    report: DEFAULT_REPORT,
    cases: new Set(),
    list: false,
    listSuites: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--suite") args.suite = argv[++i];
    else if (arg === "--report") args.report = argv[++i];
    else if (arg === "--case") args.cases.add(argv[++i]);
    else if (arg === "--list-suites") args.listSuites = true;
    else if (arg === "--list") args.list = true;
    else if (arg === "--help" || arg === "-h") {
      printHelp();
      process.exit(0);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }

  return args;
}

function printHelp() {
  console.log(`Usage: node scripts/ai-eval.mjs [--suite path] [--report path] [--case ID] [--list]
       node scripts/ai-eval.mjs --list-suites

Locally, use the newest stable Codex CLI on PATH and its preferred visible model.
CI requires an explicit provider. Override local discovery with:
  AI_EVAL_COMMAND='claude -p --output-format text --permission-mode dontAsk'

The command receives the full eval prompt on stdin and must print a JSON object:
  {"case_id":"MT-AI-001","pass":true,"score":0.9,"findings":[],"evidence":["specific observation from the supplied source"],"required_improvements":[]}
`);
}

function readJson(path) {
  return JSON.parse(readFileSync(resolve(ROOT, path), "utf8"));
}

function readText(path) {
  return readFileSync(resolve(ROOT, path), "utf8");
}

function supportingSource(testCase, file) {
  if (testCase.context_skip_test_modules?.includes(file)) {
    if (!file.endsWith(".rs")) throw new Error(`Expected Rust context in ${file}`);
    // Accept only complete, conventionally indented test modules at EOF.
    // Preserve the full text when production code follows a test module.
    const parts = readText(file).split(/(?=^#\[cfg\(test\)\]\r?$)/m);
    const testModule = /^#\[cfg\(test\)\]\r?\nmod (?:tests|\w+_tests) \{\r?\n(?:[ \t][^\r\n]*\r?\n|\r?\n)*\}\s*$/;
    while (parts.length > 1 && testModule.test(parts.at(-1))) parts.pop();
    return parts.join("");
  }
  const sections = testCase.context_json_sections?.[file];
  if (!sections) return readText(file);
  const source = readJson(file);
  const entries = sections.map((section) => {
    if (!Object.hasOwn(source, section)) {
      throw new Error(`Missing context section ${section} in ${file}`);
    }
    return [section, source[section]];
  });
  return JSON.stringify(Object.fromEntries(entries), null, 2);
}

export function buildPrompt(suite, testCase, localFiles = new Set()) {
  const evaluatorPrompt = readText(suite.evaluator_prompt);
  const subject = readText(testCase.subject_file);
  const context = (testCase.context_files ?? []).map((file) =>
    localFiles.has(file)
      ? `Supporting production file: ${file}\nSupplied on disk in the read-only checkout. Inspect the relevant definitions and callers in this file before judging. Report any evidence you cannot verify.`
      : `Supporting production file: ${file}\n\n--- SUPPORTING SOURCE START ---\n${supportingSource(testCase, file)}\n--- SUPPORTING SOURCE END ---`,
  ).join("\n\n");

  return `${evaluatorPrompt}

Case ID: ${testCase.id}
Case name: ${testCase.name}
Minimum passing score: ${testCase.min_score}

Scenario:
${testCase.scenario}

Rubric:
${testCase.rubric.map((item, index) => `${index + 1}. ${item}`).join("\n")}

Subject file: ${testCase.subject_file}

--- SUBJECT START ---
${subject}
--- SUBJECT END ---

${context}

Return only the JSON object for this case.`;
}

// Only the built-in Codex provider runs in this checkout. Keep the subject,
// rubric, filtered sources and external dependencies inline in every case.
export function localPrompt(suite, testCase) {
  const localFiles = new Set();
  let prompt = buildPrompt(suite, testCase);
  const limit = 1024 * 1024;
  if (Buffer.byteLength(prompt) >= limit) {
    const root = realpathSync(ROOT) + sep;
    const candidates = (testCase.context_files ?? [])
      .filter(file => !isAbsolute(file) && !file.split(/[\\/]/).includes("..") &&
        !testCase.context_skip_test_modules?.includes(file) && !testCase.context_json_sections?.[file] &&
        realpathSync(resolve(ROOT, file)).startsWith(root))
      .map(file => ({ file, bytes: Buffer.byteLength(readText(file)) }))
      .sort((a, b) => b.bytes - a.bytes);
    for (const { file } of candidates) {
      localFiles.add(file);
      prompt = buildPrompt(suite, testCase, localFiles);
      if (Buffer.byteLength(prompt) < limit) break;
    }
    if (Buffer.byteLength(prompt) >= limit) throw new Error("Required inline evaluation source exceeds 1 MiB");
  }
  return { prompt, localFiles: [...localFiles] };
}

// Probe once per run. Keep the executable and catalog choice fixed across cases.
function localCodex() {
  const candidates = [];
  for (const dir of new Set((process.env.PATH ?? "").split(delimiter))) {
    if (!isAbsolute(dir)) continue;
    const paths = process.platform === "win32"
      ? [join(dir, "codex.exe"), join(dir, "node_modules", "@openai", "codex", "bin", "codex.js")]
      : [join(dir, "codex")];
    for (const path of paths) {
      if (!existsSync(path)) continue;
      const [file, ...args] = path.endsWith(".js") ? [process.execPath, path] : [path];
      const probe = spawnSync(file, [...args, "--version"], {
        cwd: ROOT, encoding: "utf8", timeout: 5000, stdio: ["ignore", "pipe", "ignore"],
      });
      const version = probe.stdout?.trim().match(/^codex-cli (\d+\.\d+\.\d+)$/)?.[1];
      if (probe.status === 0 && version) candidates.push({ file, args, version });
    }
  }
  const cli = candidates.sort((a, b) => b.version.localeCompare(a.version, "en", { numeric: true }))[0];
  if (!cli) throw new Error("No stable Codex CLI found on PATH. Install Codex or set AI_EVAL_COMMAND.");

  const catalog = spawnSync(cli.file, [...cli.args, "debug", "models"], {
    cwd: ROOT, encoding: "utf8", timeout: 30000, maxBuffer: 10 * 1024 * 1024,
    stdio: ["ignore", "pipe", "ignore"],
  });
  let model;
  if (catalog.status === 0) {
    try {
      model = JSON.parse(catalog.stdout).models
        .filter((entry) => entry.visibility === "list" && entry.supported_in_api !== false &&
          typeof entry.slug === "string" && entry.slug.trim() && Number.isFinite(entry.priority))
        .sort((a, b) => a.priority - b.priority)[0]?.slug;
    } catch {
      // Never include provider output or prompt content in diagnostics.
    }
  }
  if (!model) throw new Error(`Codex ${cli.version} returned no usable model catalog. Check codex login status and codex debug models, or set AI_EVAL_COMMAND.`);
  console.log(`AI eval using Codex ${cli.version} (${model})`);
  return {
    file: cli.file,
    args: [...cli.args, "exec", "--ignore-user-config", "--ephemeral", "--sandbox", "read-only", "--disable", "multi_agent", "--model", model, "-"],
    summary: { provider: "codex", cli_version: cli.version, model },
  };
}

export function configuredProvider() {
  const command = process.env.AI_EVAL_COMMAND?.trim();
  if (command) return { file: command, args: [], summary: { provider: "command" } };
  if (process.env.CI) throw new Error("CI requires an explicit AI_EVAL_COMMAND.");
  return localCodex();
}

export function commandProvider(provider, prompt, cwd = ROOT) {
  const codex = provider.summary.provider === "codex";
  const args = codex && cwd !== ROOT ? [...provider.args.slice(0, -1), "--skip-git-repo-check", "-"] : provider.args;
  const result = spawnSync(provider.file, args, {
    cwd,
    input: prompt,
    shell: !codex,
    encoding: "utf8",
    maxBuffer: 10 * 1024 * 1024,
    env: process.env,
  });

  if (result.error) throw new Error(`Provider launch failed (${result.error.code})`);
  if (result.status !== 0) {
    const status = result.signal ?? result.status;
    if (!codex) throw new Error(`AI_EVAL_COMMAND exited with ${status}`);
    const hint = result.stderr.split("\n").some((line) =>
      line.startsWith("ERROR: ") && line.includes('"model_not_in_accessible_catalog"'))
      ? " (model unavailable for this CLI and account)" : "";
    throw new Error(`codex exec exited with ${status}${hint}`);
  }
  return result.stdout.trim();
}

function parseModelJson(output) {
  const candidate = output.trim();
  try {
    return JSON.parse(candidate);
  } catch {
    return parseWrappedModelJson(candidate);
  }
}

function parseWrappedModelJson(output) {
  try {
    return JSON.parse(output.match(/\{[\s\S]*\}/)?.[0] ?? "");
  } catch {
    throw new Error("model output did not contain valid JSON");
  }
}

function validateResult(testCase, result) {
  const errors = [];
  if (result.case_id !== testCase.id) {
    errors.push(`case_id mismatch: expected ${testCase.id}, got ${result.case_id}`);
  }
  if (typeof result.pass !== "boolean") errors.push("pass must be boolean");
  if (!Number.isFinite(result.score) || result.score < 0 || result.score > 1) {
    errors.push("score must be a number between 0 and 1");
  }
  if (!Array.isArray(result.findings)) errors.push("findings must be an array");
  if (!Array.isArray(result.evidence)) {
    errors.push("evidence must be an array");
  } else if (result.pass === true && !result.evidence.some((item) => typeof item === "string" && item.trim())) {
    errors.push("a passing verdict requires written evidence");
  }
  if (!Array.isArray(result.required_improvements)) {
    errors.push("required_improvements must be an array");
  }
  if (typeof result.score === "number" && result.score < testCase.min_score) {
    errors.push(`score ${result.score} below minimum ${testCase.min_score}`);
  }
  if (result.pass !== true) errors.push("model evaluator marked case as failing");
  return errors;
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args.listSuites) {
    const inventory = readdirSync(join(ROOT, "docs/evals"))
      .filter(
        (name) =>
          name === "ai-eval-suite.json" || name.endsWith("-ai-eval-suite.json"),
      )
      .sort()
      .map((name) => {
        const suite = `docs/evals/${name}`;
        return {
          suite,
          default: suite === DEFAULT_SUITE,
          cases: readJson(suite).cases.map((item) => item.id),
        };
      });
    console.log(JSON.stringify(inventory, null, 2));
    return;
  }
  const suite = readJson(args.suite);
  const selectedCases = suite.cases.filter(
    (testCase) => args.cases.size === 0 || args.cases.has(testCase.id),
  );

  if (args.list) {
    for (const testCase of selectedCases) {
      console.log(`${testCase.id}\t${testCase.name}`);
    }
    return;
  }

  if (selectedCases.length === 0) {
    throw new Error("no eval cases selected");
  }

  const startedAt = new Date().toISOString();
  const provider = configuredProvider();
  const results = [];

  for (const testCase of selectedCases) {
    let modelResult;
    let errors;
    let localFiles = [];
    try {
      const input = provider.summary.provider === "codex"
        ? localPrompt(suite, testCase)
        : { prompt: buildPrompt(suite, testCase), localFiles: [] };
      localFiles = input.localFiles;
      modelResult = parseModelJson(commandProvider(provider, input.prompt));
      errors = validateResult(testCase, modelResult);
    } catch (error) {
      modelResult = { pass: false, score: null };
      errors = [error.message];
    }
    results.push({
      ...modelResult,
      id: testCase.id,
      name: testCase.name,
      subject_file: testCase.subject_file,
      context_files: testCase.context_files ?? [],
      ...(localFiles.length && { context_supplied_on_disk: localFiles }),
      ...(testCase.context_skip_test_modules && {
        context_skip_test_modules: testCase.context_skip_test_modules,
      }),
      ...(testCase.context_json_sections && {
        context_json_sections: testCase.context_json_sections,
      }),
      errors,
    });
  }

  const failed = results.filter((result) => result.errors.length > 0);
  const report = {
    summary: {
      ...provider.summary,
      started_at: startedAt,
      finished_at: new Date().toISOString(),
      total: results.length,
      failed: failed.length,
    },
    cases: results,
  };

  const reportPath = resolve(ROOT, args.report);
  mkdirSync(dirname(reportPath), { recursive: true });
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`);

  if (failed.length > 0) {
    for (const result of failed) {
      console.error(`${result.id} failed: ${result.errors.join("; ")}`);
    }
    console.error(`AI eval report written to ${args.report}`);
    process.exit(1);
  }

  console.log(`AI eval passed: ${results.length}/${results.length} cases`);
  console.log(`AI eval report written to ${args.report}`);
}

try {
  if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
