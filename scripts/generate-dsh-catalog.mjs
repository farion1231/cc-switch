// Run from the repository root with a trusted DSH CLI. See docs/deepseek-harness-integration-zh.md.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const cli = process.argv[2] || "dsh";
const ids = Object.keys(
  JSON.parse(readFileSync("src/config/dshCatalog.json", "utf8")),
);
const target = "src/config/dshCatalogDefaults.ts";
const source = readFileSync(target, "utf8");
const home = mkdtempSync(join(tmpdir(), "cc-switch-dsh-"));
const env = {
  HOME: home,
  DSH_HOME: join(home, ".dsh"),
  PATH: process.env.PATH,
  TMPDIR: home,
};
const options = { cwd: home, env };
let child;
try {
  const version = execFileSync(cli, ["--version"], {
    ...options,
    encoding: "utf8",
    timeout: 10000,
  }).trim();
  assert.match(version, /^\d+\.\d+\.\d+[.\w-]*$/);
  const profile = join(env.DSH_HOME, "profiles/web");
  mkdirSync(profile, { recursive: true });
  writeFileSync(
    join(profile, "cordis.patch.yml"),
    "- id: llm-pi-ai\n  config:\n    providers:\n" +
      ids.map((id) => "      " + id + ": {}\n").join(""),
  );
  const patch = join(home, "host.yml");
  writeFileSync(
    patch,
    "- insert:\n    - id: provider-probe\n      name: ./host.mjs\n      inject: [settings, llm, authorization]\n",
  );
  writeFileSync(
    join(home, "host.mjs"),
    `
import { writeFileSync, renameSync } from "node:fs";
export function apply(ctx) {
  setTimeout(async () => {
    const rows = {};
    for (const id of ${JSON.stringify(ids)}) {
      rows[id] = [];
      for (const model of await ctx.llm.listModels(id)) {
        const info = await ctx.llm.resolveModelInfo(id,model.id);
        // resolveModelInfo lists selectable levels but omits their wire values.
        const native = ctx.llm.adapters.get(id).adapter.current().models.getModel(id, model.id);
        const levels = (info.reasoning?.efforts ?? []).map(({id: level}) => {
          const wire = native.thinkingLevelMap?.[level];
          return wire === undefined || (wire === level && level !== "off") ? level : [level, wire];
        });
        rows[id].push([model.id, model.name, info.context.contextWindow,
          model.inputModalities.includes("image"), levels]);
      }
    }
    writeFileSync("rows.tmp", JSON.stringify(rows));
    renameSync("rows.tmp", "rows.json");
  }, 500);
}`,
  );
  child = spawn(
    cli,
    [
      "web",
      "--patch",
      patch,
      "--host",
      "127.0.0.1",
      "--port",
      "0",
      "--no-open",
    ],
    { ...options, stdio: "ignore" },
  );
  const file = join(home, "rows.json");
  for (let i = 0; i < 300 && !existsSync(file) && child.exitCode === null; i++)
    await delay(100);
  assert(existsSync(file), "DSH catalog export failed or timed out");
  const rows = JSON.parse(readFileSync(file, "utf8"));
  assert(
    rows.openai
      ?.find(([id]) => id === "gpt-5.4")?.[4]
      .some(
        (tier) =>
          Array.isArray(tier) && tier[0] === "off" && tier[1] === "none",
      ),
    "Check the DSH adapter mapping before updating the snapshot",
  );
  const seen = new Set();
  // Website URLs are reviewed by hand. Only replace the model tuples.
  const next = source
    .replace(/^\/\/ DSH \S+ /, "// DSH " + version + " ")
    .replace(
      /^(  "([^"]+)": \{ websiteUrl: .* models: \[\n)[\s\S]*?(?=^  \] \},)/gm,
      (_, header, id) => {
        const models = rows[id];
        assert(
          models?.length &&
            new Set(models.map((m) => m[0])).size === models.length,
          id,
        );
        seen.add(id);
        const quote = (value) => JSON.stringify(value);
        return (
          header +
          models
            .map(([key, name, context, image, levels]) => {
              assert(
                key &&
                  name &&
                  Number.isSafeInteger(context) &&
                  context > 0 &&
                  levels.every(
                    (level) =>
                      typeof level === "string" ||
                      (Array.isArray(level) &&
                        level.length === 2 &&
                        level.every((part) => typeof part === "string")),
                  ),
                id,
              );
              return (
                "    [" +
                [
                  quote(key),
                  quote(name),
                  context,
                  image,
                  "[" + levels.map(quote).join(", ") + "]",
                ].join(", ") +
                "],\n"
              );
            })
            .join("")
        );
      },
    );
  assert.deepEqual(seen, new Set(ids));
  if (next !== source) writeFileSync(target, next);
  console.log(
    version,
    seen.size,
    "providers",
    Object.values(rows).flat().length,
    "models",
    next === source ? "unchanged" : "updated",
  );
} finally {
  if (child?.exitCode === null && child.kill()) {
    const timer = setTimeout(() => child.kill("SIGKILL"), 3000);
    await once(child, "exit");
    clearTimeout(timer);
  }
  rmSync(home, { recursive: true, force: true });
}
