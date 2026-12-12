import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
assert.equal(
  existsSync(resolve(root, "frontend/dist/builtin-packs")),
  false,
  "desktop build contains optional bundled packs",
);
assert.equal(
  existsSync(resolve(root, "frontend/dist/stickers/noto")),
  false,
  "desktop build contains animated Noto stickers",
);
console.log("Frontend assets verified: no optional bundled packs");

const notices = JSON.parse(
  readFileSync(resolve(root, "frontend/dist/licenses/desktop.json"), "utf8"),
);
assert.equal(
  notices.project,
  readFileSync(resolve(root, "LICENSE"), "utf8").trim(),
);
for (const pkg of notices.packages) {
  assert.ok(
    pkg.texts.length &&
      pkg.texts.every((index) => notices.texts[index]?.trim()),
    "Missing license text for " + pkg.name,
  );
}
for (const name of [
  "react",
  "lucide-react",
  "jsqr",
  "@fontsource-variable/space-grotesk",
  "Flagpedia",
]) {
  assert.ok(
    notices.packages.some((pkg) => pkg.name === name),
    "Missing shipped notice: " + name,
  );
}
console.log("Offline desktop notices verified");
