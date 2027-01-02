import { describe, expect, it } from "vitest";
import { getMcodeApiKey, setMcodeApiKey } from "@/utils/mcodeApiKeys";

describe("mcodeApiKeys", () => {
  // 和 mcode_config.rs 的 api_key_list_takes_precedence_over_the_single_key 对应
  it.each([
    [{ apiKey: "single" }, "single"],
    [{ apiKey: "single", apiKeys: [] }, "single"],
    [{ apiKey: "stale", apiKeys: [{ key: "a" }, { key: "b" }] }, "a"],
    [{ apiKeys: [{ key: "a", enabled: false }, { key: "b" }] }, "b"],
    [{ apiKeys: [{ key: "a", enabled: false }] }, "a"],
    [undefined, ""],
  ])("reads the key MiniMax Code uses: %j", (options, expected) => {
    expect(getMcodeApiKey(options)).toBe(expected);
  });

  it("replaces only the key in use and stays on it while it is cleared", () => {
    const options = {
      baseURL: "https://api.example.com",
      apiKey: "b",
      apiKeys: [
        { id: "k_a", key: "a", enabled: false },
        { id: "k_b", name: "Main", key: "b", enabled: true },
        { id: "k_c", key: "c", enabled: true },
      ],
    };
    const cleared = setMcodeApiKey(options, "");
    expect(getMcodeApiKey(cleared)).toBe("");
    expect(setMcodeApiKey(cleared, "new")).toEqual({
      baseURL: "https://api.example.com",
      apiKey: "new",
      apiKeys: [
        { id: "k_a", key: "a", enabled: false },
        { name: "Main", key: "new", enabled: true },
        { id: "k_c", key: "c", enabled: true },
      ],
    });
  });

  it("keeps the single-key shape when there is no key list", () => {
    expect(setMcodeApiKey({ apiKey: "old" }, "new")).toEqual({ apiKey: "new" });
  });
});
