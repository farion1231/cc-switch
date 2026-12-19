import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

const root = path.resolve(__dirname, "../..");
const workflowDir = path.join(root, ".github/workflows");

interface RemoteUse {
  file: string;
  location: string;
  uses: string;
}

function collectUses(
  value: unknown,
  file: string,
  location: string,
  result: RemoteUse[],
) {
  if (Array.isArray(value)) {
    value.forEach((item, index) =>
      collectUses(item, file, `${location}[${index}]`, result),
    );
    return;
  }
  if (!value || typeof value !== "object") return;

  for (const [key, child] of Object.entries(value)) {
    const childLocation = location ? `${location}.${key}` : key;
    if (key === "uses" && typeof child === "string") {
      result.push({ file, location: childLocation, uses: child });
    } else {
      collectUses(child, file, childLocation, result);
    }
  }
}

const allUses: RemoteUse[] = [];
for (const file of readdirSync(workflowDir).filter((name) =>
  /\.ya?ml$/.test(name),
)) {
  const workflow = parse(readFileSync(path.join(workflowDir, file), "utf8"));
  collectUses(workflow, file, "", allUses);
}

const thirdPartyUses = allUses.filter(
  ({ uses }) => !uses.startsWith("./") && !uses.startsWith("actions/"),
);

describe("workflow action pinning", () => {
  it("collects third-party actions from the workflows", () => {
    expect(thirdPartyUses.length).toBeGreaterThan(10);
  });

  it.each(thirdPartyUses)(
    "$file $location pins $uses to a 40-character commit SHA",
    ({ uses }) => {
      expect(uses).toMatch(/^[^@\s]+\/[^@\s]+@[0-9a-f]{40}$/);
    },
  );
});
