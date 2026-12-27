import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

interface Step {
  name?: string;
  id?: string;
  uses?: string;
  run?: string;
  shell?: string;
  with?: Record<string, string>;
}

interface Workflow {
  jobs: Record<string, { steps?: Step[] }>;
}

interface CompositeAction {
  inputs?: Record<string, unknown>;
  runs: { using: string; steps: Step[] };
}

const root = path.resolve(__dirname, "../..");
const readYaml = <T>(relativePath: string) =>
  parse(readFileSync(path.join(root, relativePath), "utf8")) as T;

const workflows = [
  [".github/workflows/ci.yml", 1],
  [".github/workflows/wsl2-nightly.yml", 1],
  [".github/workflows/release.yml", 3],
] as const;

function stepsFor(file: (typeof workflows)[number][0]) {
  const workflow = readYaml<Workflow>(file);
  return Object.values(workflow.jobs).flatMap((job) => job.steps ?? []);
}

describe("Rust toolchain setup", () => {
  it.each(workflows)(
    "uses the shared composite action in %s",
    (file, expectedCalls) => {
      const steps = stepsFor(file);
      const directToolchainUses = steps.filter((step) =>
        step.uses?.startsWith("dtolnay/rust-toolchain@"),
      );
      const compositeCalls = steps.filter(
        (step) => step.uses === "./.github/actions/setup-rust",
      );
      const legacyReaders = steps.filter(
        (step) => step.name === "Read pinned Rust toolchain",
      );

      expect(directToolchainUses).toEqual([]);
      expect(legacyReaders).toEqual([]);
      expect(compositeCalls).toHaveLength(expectedCalls);
    },
  );

  it("keeps components and targets configurable without changing callers", () => {
    const calls = workflows.flatMap(([file]) =>
      stepsFor(file).filter(
        (step) => step.uses === "./.github/actions/setup-rust",
      ),
    );
    const componentAware = calls.filter((step) => step.with?.components);
    const targetAware = calls.filter((step) => step.with?.targets);

    expect(componentAware).toHaveLength(1);
    expect(componentAware[0].with?.components).toContain("rustfmt, clippy");
    expect(targetAware).toHaveLength(1);
    expect(targetAware[0].with?.targets).toBe("${{ matrix.target }}");
  });

  it("reads rust-toolchain.toml and pins the toolchain action to a commit", () => {
    const action = readYaml<CompositeAction>(
      ".github/actions/setup-rust/action.yml",
    );
    expect(action.runs.using).toBe("composite");
    expect(action.inputs).toEqual({
      components: expect.anything(),
      targets: expect.anything(),
    });

    const reader = action.runs.steps.find(
      (step) => step.id === "rust-toolchain",
    );
    const installer = action.runs.steps.find((step) =>
      step.uses?.startsWith("dtolnay/rust-toolchain@"),
    );

    expect(reader?.shell).toBe("bash");
    expect(reader?.run).toContain("rust-toolchain.toml");
    expect(installer?.uses).toMatch(/^dtolnay\/rust-toolchain@[0-9a-f]{40}$/);
    expect(installer?.with).toEqual({
      toolchain: "${{ steps.rust-toolchain.outputs.channel }}",
      components: "${{ inputs.components }}",
      targets: "${{ inputs.targets }}",
    });
  });
});
