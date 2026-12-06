import type { Page } from "@playwright/test";
import { randomUUID } from "node:crypto";
import { mkdir, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import v8ToIstanbul from "v8-to-istanbul";

export async function collectPageCoverage(page: Page) {
  if (process.env.MESH_TALK_E2E_COVERAGE !== "1") return async () => {};
  await page.coverage.startJSCoverage({ resetOnNavigation: false });
  return async () => {
    const files: Record<string, number[]> = {};
    for (const entry of await page.coverage.stopJSCoverage()) {
      if (!entry.source || !/\/src\/[^?]+\.tsx?(?:\?|$)/.test(entry.url))
        continue;
      const converter = v8ToIstanbul(entry.url, 0, {
        source: entry.source,
      });
      await converter.load();
      converter.applyCoverage(entry.functions);
      for (const [url, coverage] of Object.entries(converter.toIstanbul())) {
        const lines = new Set(files[url] ?? []);
        for (const [id, statement] of Object.entries(coverage.statementMap)) {
          if (coverage.s[id] > 0) lines.add(statement.start.line);
        }
        files[url] = [...lines];
      }
    }
    const directory = resolve("coverage/e2e-parts");
    await mkdir(directory, { recursive: true });
    await writeFile(
      resolve(directory, `${randomUUID()}.json`),
      JSON.stringify(files),
    );
  };
}
