import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const root = path.resolve(__dirname, "../..");
const SETUP_ACTION = "./.github/actions/setup-node-pnpm";

interface Step {
  uses?: string;
  run?: string;
  with?: Record<string, string>;
}

function readYaml<T>(relativePath: string): T {
  return parse(readFileSync(path.join(root, relativePath), "utf8")) as T;
}

const action = readYaml<{
  runs: { using: string; steps: Step[] };
}>(".github/actions/setup-node-pnpm/action.yml");

const workflows = [
  [".github/workflows/ci.yml", "ci.yml"],
  [".github/workflows/release.yml", "release.yml"],
] as const;

describe("workflow Node.js and pnpm setup", () => {
  it("pins pnpm, reads .node-version, enables cache, and installs pnpm first", () => {
    expect(action.runs.using).toBe("composite");
    const pnpmIndex = action.runs.steps.findIndex((step) =>
      step.uses?.startsWith("pnpm/action-setup@"),
    );
    const nodeIndex = action.runs.steps.findIndex((step) =>
      step.uses?.startsWith("actions/setup-node@"),
    );

    expect(pnpmIndex).toBeGreaterThanOrEqual(0);
    expect(nodeIndex).toBeGreaterThan(pnpmIndex);
    expect(action.runs.steps[pnpmIndex].uses).toMatch(
      /^pnpm\/action-setup@[0-9a-f]{40}(?:\s+#\s+v\S+)?$/,
    );
    expect(action.runs.steps[nodeIndex].with).toMatchObject({
      "node-version-file": ".node-version",
      cache: "pnpm",
    });
  });

  it.each(workflows)(
    "%s routes every pnpm-using job through the local composite action",
    (relativePath) => {
      const source = readFileSync(path.join(root, relativePath), "utf8");
      const workflow = parse(source) as {
        jobs: Record<string, { steps?: Step[] }>;
      };

      expect(source).not.toMatch(
        /uses:\s*(?:actions\/setup-node|pnpm\/action-setup)@/,
      );
      const missing = Object.entries(workflow.jobs)
        .filter(([, job]) =>
          job.steps?.some((step) => /\bpnpm\b/.test(step.run ?? "")),
        )
        .filter(([, job]) => {
          const setups = job.steps?.filter(
            (step) => step.uses === SETUP_ACTION,
          );
          return setups?.length !== 1;
        })
        .map(([name]) => name);

      expect(missing).toEqual([]);
    },
  );

  it("replaces all eight duplicated setup pairs", () => {
    const callCount = workflows.reduce((total, [relativePath]) => {
      const source = readFileSync(path.join(root, relativePath), "utf8");
      return total + source.split(`uses: ${SETUP_ACTION}`).length - 1;
    }, 0);
    expect(callCount).toBe(8);
  });
});
