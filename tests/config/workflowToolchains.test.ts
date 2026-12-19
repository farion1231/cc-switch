import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

interface WorkflowStep {
  uses?: string;
  with?: Record<string, unknown>;
}

interface WorkflowJob {
  steps?: WorkflowStep[];
}

interface Workflow {
  jobs?: Record<string, WorkflowJob>;
}

const root = path.resolve(__dirname, "../..");
const workflowDir = path.join(root, ".github/workflows");
const workflows = readdirSync(workflowDir)
  .filter((file) => /\.ya?ml$/.test(file))
  .map((file) => ({
    file,
    data: parse(readFileSync(path.join(workflowDir, file), "utf8")) as Workflow,
  }));

const setupNodeSteps = workflows.flatMap(({ file, data }) =>
  Object.entries(data.jobs ?? {}).flatMap(([job, config]) =>
    (config.steps ?? [])
      .filter((step) => step.uses?.startsWith("actions/setup-node@"))
      .map((step) => ({ file, job, step })),
  ),
);

const nodeVersion = readFileSync(
  path.join(root, ".node-version"),
  "utf8",
).trim();
const packageJson = JSON.parse(
  readFileSync(path.join(root, "package.json"), "utf8"),
) as { engines?: { node?: string } };

describe("workflow Node toolchain", () => {
  it("finds setup-node steps in every workflow", () => {
    expect(setupNodeSteps.length).toBeGreaterThanOrEqual(8);
  });

  it.each(setupNodeSteps)(
    "$file :: $job reads the pinned .node-version",
    ({ step }) => {
      expect(step.with?.["node-version-file"]).toBe(".node-version");
      expect(step.with?.["node-version"]).toBeUndefined();
    },
  );

  it("declares the minimum Node range supported by the toolchain", () => {
    expect(nodeVersion).toMatch(/^22\./);
    expect(packageJson.engines?.node).toBe("^20.19.0 || >=22.12.0");
  });
});
