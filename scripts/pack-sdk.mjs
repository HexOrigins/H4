// Builds one installable tarball of the TypeScript client: the SDK with the generated contract inside it, compiled,
// because Node does not run TypeScript found under node_modules. Usage: node scripts/pack-sdk.mjs <version>
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const version = process.argv[2];
if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) throw new Error("usage: pack-sdk.mjs <major.minor.patch>");
const out = resolve("dist");
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(tmpdir(), "h4-sdk-"));
try {
  writeFileSync(join(work, "contracts.ts"), readFileSync("packages/contracts/src/index.ts"));
  writeFileSync(
    join(work, "index.ts"),
    readFileSync("packages/sdk/src/index.ts", "utf8").replaceAll('"@h4/contracts"', '"./contracts.ts"') +
      '\nexport * from "./contracts.ts";\n',
  );
  writeFileSync(
    join(work, "package.json"),
    JSON.stringify(
      {
        name: "@h4/sdk",
        version,
        license: "AGPL-3.0-only",
        type: "module",
        exports: { ".": { types: "./index.d.ts", default: "./index.js" } },
        files: ["index.js", "index.d.ts", "contracts.js", "contracts.d.ts"],
      },
      null,
      2,
    ),
  );
  execFileSync(
    resolve("node_modules/.bin/tsc"),
    [
      "--ignoreConfig",
      "--target", "ES2024",
      "--module", "NodeNext",
      "--strict",
      "--declaration",
      "--verbatimModuleSyntax",
      "--rewriteRelativeImportExtensions",
      "--lib", "ES2024,DOM",
      "--types", "node",
      "--typeRoots", resolve("node_modules/@types"),
      "--rootDir", work,
      "--outDir", work,
      join(work, "index.ts"),
      join(work, "contracts.ts"),
    ],
    { stdio: "inherit" },
  );
  copyFileSync("LICENSE", join(work, "LICENSE"));
  copyFileSync("packages/sdk/README.md", join(work, "README.md"));
  execFileSync("npm", ["pack", "--pack-destination", out], { cwd: work, stdio: "inherit" });
} finally {
  rmSync(work, { recursive: true, force: true });
}
