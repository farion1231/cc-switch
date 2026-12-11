import { describe, expect, it } from "vitest";
import { applyGeneration, detectGeneration } from "./claudeModelGenerations";

describe("detectGeneration", () => {
  it("recognises hyphenated and dotted generations", () => {
    expect(detectGeneration("claude-sonnet-5-5", "sonnet")).toBe("5-5");
    expect(detectGeneration("claude-sonnet-5.5", "sonnet")).toBe("5-5");
    expect(detectGeneration("anthropic/claude-haiku-4.5", "haiku")).toBe("4-5");
    expect(detectGeneration("claude-opus-4-6", "opus")).toBe("4-6");
    expect(detectGeneration("claude-fable-5", "fable")).toBe("5");
  });

  it("returns undefined for models without a recognisable generation", () => {
    expect(detectGeneration("", "sonnet")).toBeUndefined();
    expect(detectGeneration("deepseek-v4-pro", "sonnet")).toBeUndefined();
  });

  it("keeps generations that are not in the preset list (typed by hand)", () => {
    expect(detectGeneration("claude-sonnet-9-9", "sonnet")).toBe("9-9");
  });

  it("ignores trailing markers", () => {
    expect(detectGeneration("claude-sonnet-5-5-20261001", "sonnet")).toBe(
      "5-5",
    );
  });

  it("treats an eight-digit second segment as a date, not a minor version", () => {
    expect(detectGeneration("claude-sonnet-4-20250514", "sonnet")).toBe("4");
    expect(detectGeneration("claude-haiku-4-5-20251001", "haiku")).toBe("4-5");
  });
});

describe("applyGeneration", () => {
  it("keeps gateway prefixes", () => {
    expect(applyGeneration("anthropic/claude-haiku-4.5", "haiku", "5-5")).toBe(
      "anthropic/claude-haiku-5.5",
    );
  });

  it("keeps the hyphen style", () => {
    expect(applyGeneration("claude-sonnet-4", "sonnet", "5-5")).toBe(
      "claude-sonnet-5-5",
    );
  });

  it("keeps the dot style", () => {
    expect(applyGeneration("claude-opus-5.5", "opus", "4-6")).toBe(
      "claude-opus-4.6",
    );
  });

  it("builds a fresh id when the field is empty or custom", () => {
    expect(applyGeneration("", "haiku", "4-5")).toBe("claude-haiku-4-5");
    expect(applyGeneration("my-gateway-model", "opus", "5-5")).toBe(
      "claude-opus-5-5",
    );
  });

  it("round-trips through detectGeneration", () => {
    for (const [model, role] of [
      ["claude-sonnet-5-5", "sonnet"],
      ["anthropic/claude-opus-5", "opus"],
      ["claude-fable-5-1", "fable"],
      ["claude-haiku-4.5", "haiku"],
    ] as const) {
      const generation = detectGeneration(model, role);
      expect(generation).toBeDefined();
      expect(
        detectGeneration(applyGeneration(model, role, generation!), role),
      ).toBe(generation);
    }
  });
});
