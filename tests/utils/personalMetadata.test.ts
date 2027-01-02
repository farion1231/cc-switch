import { describe, expect, it } from "vitest";
import { countTags, matchesTag, parseTagInput } from "@/utils/personalMetadata";

describe("personal metadata", () => {
  it("trims both comma styles and keeps the first occurrence of each spelling", () => {
    expect(parseTagInput("  docs， ,Docs, my tools，docs,Docs, ")).toEqual([
      "docs",
      "Docs",
      "my tools",
    ]);
    expect(parseTagInput(" ，,   ")).toEqual([]);
  });

  it("counts items per tag in first-seen order", () => {
    const items = [{ tags: ["a", "b", "a"] }, {}, { tags: ["A", "a"] }];
    expect([...countTags(items)]).toEqual([
      ["a", 2],
      ["b", 1],
      ["A", 1],
    ]);
  });

  it("matches complete, case-sensitive tags and accepts untagged items without a filter", () => {
    const item = { tags: ["Docs", "my tools"] };
    expect(matchesTag(item, "Docs")).toBe(true);
    expect(matchesTag(item, "docs")).toBe(false);
    expect(matchesTag(item, "tools")).toBe(false);
    expect(matchesTag({}, "Docs")).toBe(false);
    expect(matchesTag({}, null)).toBe(true);
  });
});
