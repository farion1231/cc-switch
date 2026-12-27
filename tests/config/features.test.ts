import { describe, expect, it } from "vitest";
import {
  FEATURE_IDS,
  disabledFeaturesAfter,
  featureOfView,
  isFeatureEnabled,
  isViewAvailable,
  isViewListed,
} from "@/config/features";

describe("feature switches", () => {
  it("treats every feature as on until a list says otherwise", () => {
    for (const settings of [undefined, null, {}, { disabledFeatures: [] }]) {
      for (const feature of FEATURE_IDS) {
        expect(isFeatureEnabled(settings, feature)).toBe(true);
      }
    }
    const settings = { disabledFeatures: ["mcp", "usage"] };
    expect(isFeatureEnabled(settings, "mcp")).toBe(false);
    expect(isFeatureEnabled(settings, "skills")).toBe(true);
  });

  it("keeps the list in a fixed order and drops it once empty", () => {
    let list = disabledFeaturesAfter({}, "usage", false);
    list = disabledFeaturesAfter({ disabledFeatures: list }, "mcp", false);
    expect(list).toEqual(["mcp", "usage"]);
    list = disabledFeaturesAfter({ disabledFeatures: list }, "mcp", true);
    expect(list).toEqual(["usage"]);
    expect(
      disabledFeaturesAfter({ disabledFeatures: list }, "usage", true),
    ).toBeUndefined();
  });

  it("keeps ids this version does not know, like the backend", () => {
    const settings = { disabledFeatures: ["someday", "skills"] };
    expect(disabledFeaturesAfter(settings, "skills", true)).toEqual([
      "someday",
    ]);
    expect(disabledFeaturesAfter(settings, "mcp", false)).toEqual([
      "mcp",
      "skills",
      "someday",
    ]);
  });

  it("maps each feature page to its feature and leaves the rest always on", () => {
    expect(featureOfView("skillsDiscovery")).toBe("skills");
    expect(FEATURE_IDS.map((feature) => featureOfView(feature)).sort()).toEqual(
      [...FEATURE_IDS].sort(),
    );

    const allOff = { disabledFeatures: [...FEATURE_IDS] };
    for (const view of ["providers", "apps", "settings"] as const) {
      expect(featureOfView(view)).toBeNull();
      expect(isViewListed(allOff, view)).toBe(true);
      expect(isViewAvailable(allOff, view)).toBe(true);
    }
    expect(isViewListed(allOff, "skillsDiscovery")).toBe(false);
    expect(isViewAvailable(allOff, "skillsDiscovery")).toBe(false);
    expect(isViewAvailable({ disabledFeatures: ["mcp"] }, "skills")).toBe(true);
  });

  it("only hides the entry of the auth center, so links to it keep working", () => {
    const off = { disabledFeatures: ["auth"] };
    expect(isViewListed(off, "auth")).toBe(false);
    expect(isViewAvailable(off, "auth")).toBe(true);
  });
});
