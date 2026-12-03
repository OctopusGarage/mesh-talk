#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const DEFAULT_SUITE = "docs/evals/ai-eval-suite.json";
const DEFAULT_REPORT = "target/ai-eval/report.json";

function parseArgs(argv) {
  const args = {
    suite: DEFAULT_SUITE,
    report: DEFAULT_REPORT,
    cases: new Set(),
    list: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--suite") args.suite = argv[++i];
    else if (arg === "--report") args.report = argv[++i];
    else if (arg === "--case") args.cases.add(argv[++i]);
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

Runs the real AI eval suite. Configure a model provider with:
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

function buildPrompt(suite, testCase) {
  const evaluatorPrompt = readText(suite.evaluator_prompt);
  const subject = readText(testCase.subject_file);
  const context = (testCase.context_files ?? []).map((file) =>
    `Supporting production file: ${file}\n\n--- SUPPORTING SOURCE START ---\n${supportingSource(testCase, file)}\n--- SUPPORTING SOURCE END ---`,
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

function configuredProvider() {
  const command = process.env.AI_EVAL_COMMAND?.trim();
  if (!command) {
    throw new Error(
      "No AI eval model provider configured. Set AI_EVAL_COMMAND to a non-interactive model command. You may wrap OPENAI_API_KEY, ANTHROPIC_API_KEY, Codex, Claude Code, OpenAI CLI, or a local model behind that command.",
    );
  }

  return command;
}

function commandProvider(command, prompt) {
  const result = spawnSync(command, {
    cwd: ROOT,
    input: prompt,
    shell: true,
    encoding: "utf8",
    maxBuffer: 10 * 1024 * 1024,
    env: process.env,
  });

  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`AI_EVAL_COMMAND exited with ${result.signal ?? result.status}`);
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
    try {
      modelResult = parseModelJson(commandProvider(provider, buildPrompt(suite, testCase)));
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
      ...(testCase.context_json_sections && {
        context_json_sections: testCase.context_json_sections,
      }),
      errors,
    });
  }

  const failed = results.filter((result) => result.errors.length > 0);
  const report = {
    summary: {
      provider: "command",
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
  main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exit(1);
}
