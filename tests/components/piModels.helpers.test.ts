import { describe, expect, it } from "vitest";
import {
  buildPiProviderMeta,
  reorderPiModels,
} from "@/components/providers/forms/helpers/piModels";

describe("reorderPiModels", () => {
  it("moves the dragged model onto the drop target and keeps every row", () => {
    const models = [
      { key: "a", id: "glm-5.4" },
      { key: "b", id: "glm-5.3-flashx" },
      { key: "c", id: "gpt-6.3-astra" },
    ];

    const moved = reorderPiModels(models, "c", "a");

    expect(moved.map((model) => model.id)).toEqual([
      "gpt-6.3-astra",
      "glm-5.4",
      "glm-5.3-flashx",
    ]);
    expect(moved[1]).toBe(models[0]);
    expect(models.map((model) => model.id)).toEqual([
      "glm-5.4",
      "glm-5.3-flashx",
      "gpt-6.3-astra",
    ]);
  });

  it("returns the same array for a no-op drop or an unknown row", () => {
    const models = [{ key: "a" }, { key: "b" }];

    expect(reorderPiModels(models, "a", "a")).toBe(models);
    expect(reorderPiModels(models, "missing", "b")).toBe(models);
    expect(reorderPiModels(models, "a", "missing")).toBe(models);
    expect(reorderPiModels([], "a", "b")).toEqual([]);
  });
});

describe("buildPiProviderMeta", () => {
  it("stores the switch only while it is on and keeps the saved meta", () => {
    expect(buildPiProviderMeta(undefined, false)).toBeUndefined();
    expect(buildPiProviderMeta(undefined, true)).toEqual({
      piDefaultModelSync: true,
    });
    expect(
      buildPiProviderMeta({ isPartner: true, usage_script: undefined }, true),
    ).toEqual({ isPartner: true, piDefaultModelSync: true });
  });

  it("drops a previously saved flag when the user turns the switch off", () => {
    const initialMeta = { isPartner: true, piDefaultModelSync: true };

    expect(buildPiProviderMeta(initialMeta, false)).toEqual({
      isPartner: true,
    });
    expect(initialMeta).toEqual({ isPartner: true, piDefaultModelSync: true });
  });
});
