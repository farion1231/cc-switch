import { describe, expect, it } from "vitest";
import { buildTextDiff } from "@/lib/textDiff";

describe("buildTextDiff", () => {
  it.each([
    ["", ""],
    ["a\nb\nc", "a\nchanged\nc"],
    ["a\nb\na\nb", "b\na\nb\na"],
    ["a\n", "a"],
    ["", "new\n"],
    ["removed\n", ""],
    ["中\r\n文", "中\n新"],
    [
      Array.from({ length: 600 }, (_, i) => `old ${i}`).join("\n"),
      Array.from({ length: 600 }, (_, i) => `new ${i}`).join("\n"),
    ],
  ])(
    "reconstructs both sides, including line endings and large previews",
    (before, after) => {
      const lines = buildTextDiff(before, after).split("\n").slice(1);
      const reconstruct = (excluded: string) =>
        lines
          .filter((line) => /^[ +\-]/.test(line) && !line.startsWith(excluded))
          .map((line) => line.slice(1))
          .join("\n");
      expect(reconstruct("+")).toBe(before.replace(/\r\n/g, "\n"));
      expect(reconstruct("-")).toBe(after.replace(/\r\n/g, "\n"));
    },
  );

  it("keeps unchanged lines between separate edits", () => {
    const diff = buildTextDiff(
      "a\nold\nshared\nold2\nz",
      "a\nnew\nshared\nnew2\nz",
    );
    expect(diff).toContain(" shared\n");
    expect(diff).toContain("-old\n+new");
  });
});
