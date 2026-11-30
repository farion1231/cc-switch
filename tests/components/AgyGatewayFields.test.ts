import { describe, expect, it } from "vitest";
import {
  agyGatewayFromSettings,
  agyGatewayToSettings,
  agyModelIds,
} from "@/components/providers/forms/AgyGatewayFields";

describe("Antigravity gateway draft", () => {
  it("reads the row's gateway with the default model first", () => {
    const draft = agyGatewayFromSettings({
      env: { GEMINI_API_KEY: "fixture" },
      gateway: {
        wireProtocol: "openai",
        models: ["a", "b", " ", 3],
        defaultModel: "b",
        caCertPath: "/ca.pem",
        customHeaders: { "x-team": "1" },
      },
    });
    expect({ ...draft, models: agyModelIds(draft) }).toEqual({
      wireProtocol: "openai",
      models: ["b", "a"],
      caCertPath: "/ca.pem",
      rest: { customHeaders: { "x-team": "1" } },
    });
  });

  it("writes back the options and keeps keys the form does not edit", () => {
    expect(
      agyGatewayToSettings({
        wireProtocol: "openai",
        models: [" b", "a ", "b", "", " "].map((id, index) => ({
          rowId: `r${index}`,
          id,
        })),
        caCertPath: " /ca.pem ",
        rest: { customHeaders: { "x-team": "1" } },
      }),
    ).toEqual({
      customHeaders: { "x-team": "1" },
      wireProtocol: "openai",
      models: ["b", "a"],
      defaultModel: "b",
      caCertPath: "/ca.pem",
    });
  });

  it("leaves no gateway object when every option is the default", () => {
    const draft = agyGatewayFromSettings({ env: {} });
    expect(draft.wireProtocol).toBe("genai");
    expect(agyGatewayToSettings(draft)).toBeUndefined();
  });
});
