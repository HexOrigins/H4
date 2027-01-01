import assert from "node:assert/strict";
import { readFileSync, readdirSync, existsSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";

const root = resolve(import.meta.dirname, "..");

test("each canonical skill has a Claude discovery wrapper", () => {
  const canonical = readdirSync(resolve(root, ".agents/skills"), { withFileTypes: true }).filter(
    (entry) => entry.isDirectory(),
  );
  const wrappers = readdirSync(resolve(root, ".claude/skills"), { withFileTypes: true }).filter(
    (entry) => entry.isDirectory(),
  );
  assert.deepEqual(
    canonical.map((entry) => entry.name).sort(),
    wrappers.map((entry) => entry.name).sort(),
  );
  assert.ok(canonical.length > 0);
  for (const entry of canonical) {
    const relative = `.agents/skills/${entry.name}/SKILL.md`;
    assert.ok(readFileSync(resolve(root, relative), "utf8").includes(`name: ${entry.name}`));
    assert.ok(
      readFileSync(resolve(root, ".claude", "skills", entry.name, "SKILL.md"), "utf8").includes(
        relative,
      ),
    );
  }
  assert.match(readFileSync(resolve(root, "CLAUDE.md"), "utf8"), /^@AGENTS\.md$/m);
});

test("architecture, migration reference and CI are present", () => {
  const required = [
    "docs/specs/h4-v2-platform.md",
    "docs/architecture/repository.md",
    "docs/internals/agent-development.md",
    "docs/operations/ci-v2.md",
    "docs/design-decisions.md",
    "LICENSE",
    "src/h4",
    "supabase/migrations",
    ".github/workflows/ci.yml",
    "Cargo.toml",
    "pnpm-lock.yaml",
  ];
  for (const path of required) assert.ok(existsSync(resolve(root, path)), path);
});
