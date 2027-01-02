// macOS-only comparison using the same JavaScriptCore engine family as WKWebView.
// Run from the repository root, for example:
// node scripts/benchmark-usage-formatters.mjs --base-ref <commit-before-this-change>
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import ts from "typescript";

if (process.platform !== "darwin") {
  throw new Error(
    "This benchmark requires macOS JavaScriptCore and /usr/bin/time -l",
  );
}
const argIndex = process.argv.indexOf("--base-ref");
const baseRef = argIndex >= 0 ? process.argv[argIndex + 1] : undefined;
if (!baseRef || baseRef.startsWith("-")) {
  throw new Error(
    "Usage: node scripts/benchmark-usage-formatters.mjs --base-ref <commit>",
  );
}
const baseCommit = execFileSync(
  "git",
  ["rev-parse", "--verify", baseRef + "^{commit}"],
  {
    encoding: "utf8",
  },
).trim();
const repository = execFileSync("git", ["rev-parse", "--show-toplevel"], {
  encoding: "utf8",
}).trim();
const jsc =
  "/System/Library/Frameworks/JavaScriptCore.framework/Versions/A/Helpers/jsc";
const scratch = mkdtempSync(
  path.join(tmpdir(), "cc-switch-formatter-benchmark-"),
);

function sourceAt(relative, baseline) {
  return baseline
    ? execFileSync("git", ["show", baseCommit + ":" + relative], {
        cwd: repository,
        encoding: "utf8",
      })
    : readFileSync(path.join(repository, relative), "utf8");
}

function functions(source, names) {
  const parsed = ts.createSourceFile(
    "source.tsx",
    source,
    ts.ScriptTarget.Latest,
    true,
    ts.ScriptKind.TSX,
  );
  return names
    .map((name) => {
      const declaration = parsed.statements.find(
        (node) => ts.isFunctionDeclaration(node) && node.name?.text === name,
      );
      assert.ok(declaration, "Missing function: " + name);
      return declaration.getText(parsed).replace(/^export\s+/, "");
    })
    .join("\n");
}

function run(kind, baseline) {
  const format = sourceAt("src/components/usage/format.ts", baseline);
  let source;
  if (kind === "date") {
    source =
      functions(format, ["parseFiniteNumber"]) +
      "\n" +
      functions(
        sourceAt("src/components/usage/UsageTrendChart.tsx", baseline),
        ["hitRateOf", "buildUsageTrendChartData"],
      );
    source += `
const rows = Array.from({ length: 500 }, (_, i) => ({
  date: new Date(Date.UTC(2025, 11, 30, i)).toISOString(),
  totalInputTokens: 10, totalOutputTokens: 5,
  totalCacheCreationTokens: 1, totalCacheReadTokens: 2, totalCost: "0.02",
}));
const options = { isHourly: true, dateLocale: "zh-CN",
  startDate: Date.parse(rows[0].date) / 1000,
  endDate: Date.parse(rows[499].date) / 1000 };
const start = Date.now();
let checksum = 0;
for (let frame = 0; frame < 50; frame++) {
  for (const row of buildUsageTrendChartData(rows, options)) {
    checksum += row.label.length + row.tooltipLabel.length;
  }
}
print(JSON.stringify({ batches: 50, rowsPerBatch: 500, elapsedMs: Date.now() - start, checksum }));
`;
  } else {
    source =
      (baseline
        ? ""
        : sourceAt("src/lib/intlFormatters.ts", false).replace(
            /^export\s+/gm,
            "",
          )) +
      "\n" +
      functions(format, ["parseFiniteNumber", "fmtInt"]);
    source += `
const start = Date.now();
let checksum = 0;
for (let i = 0; i < 50000; i++) checksum += fmtInt(i, "en-US").length;
print(JSON.stringify({ calls: 50000, elapsedMs: Date.now() - start, checksum }));
`;
  }
  const javascript = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const filename = path.join(
    scratch,
    kind + (baseline ? "-before.js" : "-after.js"),
  );
  writeFileSync(filename, javascript);
  const result = spawnSync("/usr/bin/time", ["-l", jsc, filename], {
    encoding: "utf8",
    timeout: 60000,
    maxBuffer: 4 * 1024 * 1024,
  });
  if (result.error || result.status !== 0) {
    throw result.error ?? new Error(result.stderr || result.stdout);
  }
  const stats = JSON.parse(result.stdout.trim());
  for (const [key, pattern] of [
    ["peakMemoryFootprintBytes", /(\d+)\s+peak memory footprint/],
    ["maxResidentBytes", /(\d+)\s+maximum resident set size/],
  ]) {
    const value = result.stderr.match(pattern);
    assert.ok(value, "Missing /usr/bin/time measurement: " + key);
    stats[key] = Number(value[1]);
  }
  return stats;
}

try {
  const results = {};
  for (const kind of ["date", "number"]) {
    const before = run(kind, true);
    const after = run(kind, false);
    assert.equal(
      after.checksum,
      before.checksum,
      kind + " output checksum changed",
    );
    results[kind] = { before, after };
  }
  console.log(
    JSON.stringify(
      {
        baseCommit,
        engine: "macOS JavaScriptCore",
        note: "Isolated formatter workload, not a live application heap or long-term leak measurement. Results vary by machine and OS.",
        results,
      },
      null,
      2,
    ),
  );
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
