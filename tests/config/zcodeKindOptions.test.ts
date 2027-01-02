import { describe, expect, it } from "vitest";
import { zcodeKindOptions } from "@/config/zcodeProviderPresets";

describe("zcodeKindOptions", () => {
  const values = (...kinds: (string | undefined)[]) =>
    zcodeKindOptions(...kinds).map(({ value }) => value);

  it("adds only protocols the provider already uses in ZCode", () => {
    const common = ["anthropic", "openai-compatible", "openai"];
    expect(values("anthropic", undefined, "custom")).toEqual(common);
    expect(
      values("google-generative-ai", "google-generative-ai", "openai"),
    ).toEqual([...common, "google-generative-ai"]);
    expect(zcodeKindOptions("api:future").at(-1)).toEqual({
      value: "api:future",
      label: "future",
    });
  });
});
