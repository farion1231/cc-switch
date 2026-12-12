import { withModelReasoning } from "@/components/providers/forms/helpers/opencodeFormUtils";
import { describe, expect, it } from "vitest";
import {
  constrainDshCodexReasoningModels,
  dshCodexReasoningChoices,
  dshCodexReasoningModelsValid,
  mergeDshCodexModelEdits,
} from "@/components/providers/forms/helpers/dshCodexReasoning";

describe("DSH Codex reasoning choices", () => {
  const models = {
    first: {
      name: "First",
      reasoningEfforts: { off: null, low: "low", high: "high" },
    },
    second: {
      name: "Second",
      reasoningEfforts: { low: "low", medium: "medium" },
    },
  };
  it("removes unsupported off from saved declarations while preserving unknown models", () => {
    const result = constrainDshCodexReasoningModels(models, [
      {
        id: "first",
        ownedBy: "Codex",
        reasoningEfforts: ["low", "high", "max"],
      },
    ]);
    expect(result.first.reasoningEfforts).toEqual({ low: "low", high: "high" });
    expect(result.second).toBe(models.second);
    expect(models.first.reasoningEfforts.off).toBeNull();
  });
  it("offers the intersection of configured models", () => {
    expect(dshCodexReasoningChoices(models, [])).toEqual(["low"]);
  });
  it("does not infer off support when the catalog omits none", () => {
    expect(
      dshCodexReasoningChoices({ first: models.first }, [
        { id: "first", ownedBy: null, reasoningEfforts: ["low", "high"] },
      ]),
    ).toEqual(["low", "high"]);
  });
  it("maps advertised none to DSH off and retains declared limits", () => {
    expect(
      dshCodexReasoningChoices({ first: models.first }, [
        {
          id: "first",
          ownedBy: null,
          reasoningEfforts: ["none", "low", "xhigh", "max"],
        },
      ]),
    ).toEqual(["off", "low"]);
  });
  it("keeps manual declarations when metadata is unavailable", () => {
    expect(dshCodexReasoningChoices({ first: models.first }, [])).toEqual([
      "off",
      "low",
      "high",
    ]);
  });
  it("does not apply an explicit reasoning effort to a non-reasoning model", () => {
    expect(
      dshCodexReasoningChoices(
        { model: { name: "Plain", reasoningEfforts: false } },
        [],
      ),
    ).toEqual([]);
  });
});

describe("evaluation: advertised capabilities vs actual wire values", () => {
  it("rejects a level whose configured wire value is unsupported", () => {
    const models = {
      example: { name: "Example", reasoningEfforts: { low: "not-supported" } },
    };
    expect(
      dshCodexReasoningChoices(models, [
        { id: "example", ownedBy: "Codex", reasoningEfforts: ["low"] },
      ]),
    ).not.toContain("low");
  });
  it("does not preserve an explicitly unsupported off-only declaration as valid output", () => {
    const models = {
      example: { name: "Example", reasoningEfforts: { off: null } },
    };
    const result = constrainDshCodexReasoningModels(models, [
      { id: "example", ownedBy: "Codex", reasoningEfforts: ["low", "high"] },
    ]);
    expect(result.example.reasoningEfforts).not.toHaveProperty("off");
  });
});

describe("native capability boundaries", () => {
  const catalog = [
    {
      id: "example",
      ownedBy: null,
      reasoningEfforts: ["low", "high", "xhigh", "max", "ultra"],
    },
  ];
  it("fills a manually added known model with native-compatible levels", () => {
    const input = { example: { name: "Example" } };
    const prepared = constrainDshCodexReasoningModels(input, catalog);
    expect(prepared.example.reasoningEfforts).toEqual({
      low: "low",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    });
    expect(dshCodexReasoningChoices(input, catalog)).toEqual([
      "low",
      "high",
      "xhigh",
      "max",
    ]);
    expect(input.example).not.toHaveProperty("reasoningEfforts");
  });
  it("checks mapped wire values rather than assuming a level maps to itself", () => {
    const input = {
      example: { name: "Custom", reasoningEfforts: { max: "ultra" } },
    };
    expect(dshCodexReasoningChoices(input, catalog)).toEqual(["max"]);
    expect(
      dshCodexReasoningChoices(input, [
        { ...catalog[0], reasoningEfforts: ["max"] },
      ]),
    ).toEqual([]);
  });
  it.each([[[]], [["none"]], [["ultra"]]])(
    "does not restore rejected mappings from metadata %j",
    (efforts) => {
      const input = {
        example: { name: "Example", reasoningEfforts: { low: "low" } },
      };
      const prepared = constrainDshCodexReasoningModels(input, [
        { ...catalog[0], reasoningEfforts: efforts },
      ]);
      expect(dshCodexReasoningModelsValid(prepared)).toBe(false);
      expect(
        dshCodexReasoningChoices(input, [
          { ...catalog[0], reasoningEfforts: efforts },
        ]),
      ).toEqual([]);
    },
  );
  it("does not infer explicit reasoning for unknown manually added models", () => {
    expect(
      dshCodexReasoningChoices({ unknown: { name: "Unknown" } }, []),
    ).toEqual([]);
    expect(dshCodexReasoningChoices({}, [])).toEqual([]);
  });
  it("rejects off-only native declarations even without a provider default", () => {
    expect(
      dshCodexReasoningModelsValid({
        example: { name: "Off only", reasoningEfforts: { off: null } },
      }),
    ).toBe(false);
  });
  it("retains explicit disabled models and handles known non-reasoning models", () => {
    const prepared = constrainDshCodexReasoningModels(
      { example: { name: "Plain" } },
      [{ ...catalog[0], reasoningEfforts: [] }],
    );
    expect(prepared.example.reasoningEfforts).toBe(false);
    expect(dshCodexReasoningModelsValid(prepared)).toBe(true);
    const disabled = {
      example: { name: "Disabled", reasoningEfforts: false as const },
    };
    expect(constrainDshCodexReasoningModels(disabled, catalog)).toEqual(
      disabled,
    );
  });
});

describe("reasoning preview edits", () => {
  it("retains raw capabilities across unrelated edits and account changes", () => {
    const original = {
      example: {
        name: "Before",
        reasoningEfforts: { low: "low", high: "high" },
      },
    };
    const preview = constrainDshCodexReasoningModels(original, [
      { id: "example", ownedBy: null, reasoningEfforts: ["low"] },
    ]);
    const edited = mergeDshCodexModelEdits(original, preview, {
      example: { ...preview.example, name: "After" },
    });
    expect(edited.example).toEqual({ ...original.example, name: "After" });
    expect(
      dshCodexReasoningChoices(edited, [
        { id: "example", ownedBy: null, reasoningEfforts: ["low", "high"] },
      ]),
    ).toEqual(["low", "high"]);
    expect(
      mergeDshCodexModelEdits(original, preview, { renamed: preview.example })
        .renamed.reasoningEfforts,
    ).toEqual(original.example.reasoningEfforts);
  });
  it("retains explicit reasoning edits rather than restoring the preview", () => {
    const original = {
      example: {
        name: "Example",
        reasoningEfforts: { low: "low", high: "high" },
      },
    };
    const preview = constrainDshCodexReasoningModels(original, []);
    expect(
      mergeDshCodexModelEdits(original, preview, {
        example: { ...preview.example, reasoningEfforts: false },
      }).example.reasoningEfforts,
    ).toBe(false);
  });
});

describe("batched reasoning preview edits", () => {
  const original = {
    example: {
      name: "Example",
      reasoningEfforts: { low: "low", medium: "medium", high: "high" },
    },
  };
  const preview = constrainDshCodexReasoningModels(original, [
    { id: "example", ownedBy: null, reasoningEfforts: ["low", "medium"] },
  ]);
  it("preserves hidden levels when changing one visible level", () => {
    const edited = mergeDshCodexModelEdits(original, preview, {
      example: { ...preview.example, reasoningEfforts: { low: "low" } },
    });
    expect(edited.example.reasoningEfforts).toEqual({
      low: "low",
      high: "high",
    });
  });
  it("preserves raw levels across rename and immediate metadata callbacks", () => {
    const renamed = mergeDshCodexModelEdits(original, preview, {
      renamed: preview.example,
    });
    const filled = mergeDshCodexModelEdits(renamed, preview, {
      renamed: { ...preview.example, limit: { context: 8192 } },
    });
    expect(filled.renamed.reasoningEfforts).toEqual(
      original.example.reasoningEfforts,
    );
    expect(filled.renamed.limit).toEqual({ context: 8192 });
  });
});

it("keeps hidden levels when the last visible level is removed", () => {
  const original = {
    example: {
      name: "Example",
      reasoningEfforts: { low: "low", high: "high" },
    },
  };
  const preview = constrainDshCodexReasoningModels(original, [
    { id: "example", ownedBy: null, reasoningEfforts: ["low"] },
  ]);
  expect(
    mergeDshCodexModelEdits(original, preview, {
      example: { ...preview.example, reasoningEfforts: {} },
    }).example.reasoningEfforts,
  ).toEqual({ high: "high" });
});

it("re-enables reasoning using known native-compatible model capabilities", () => {
  const catalog = [
    { id: "example", ownedBy: null, reasoningEfforts: ["xhigh"] },
  ];
  const original = { example: { name: "Example", reasoningEfforts: false } };
  const preview = constrainDshCodexReasoningModels(original, catalog);
  const edited = { example: withModelReasoning(preview.example, true, "dsh") };
  const next = mergeDshCodexModelEdits(original, preview, edited, catalog);
  expect(next.example.reasoningEfforts).toEqual({ xhigh: "xhigh" });
  expect(dshCodexReasoningChoices(next, catalog)).toEqual(["xhigh"]);
  const disabled = constrainDshCodexReasoningModels(
    {
      example: {
        name: "Legacy",
        reasoning: false,
        reasoningEfforts: { xhigh: "xhigh" },
      },
    },
    catalog,
  );
  expect(disabled.example.reasoningEfforts).toBe(false);
});
