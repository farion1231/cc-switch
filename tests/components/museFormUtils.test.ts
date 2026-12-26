import { describe, expect, it } from "vitest";
import {
  MUSE_EMPTY_CONFIG,
  composeMuseConfig,
  museApiKey,
  parseMuseFields,
  type MuseFields,
} from "@/components/providers/forms/helpers/museFormUtils";

const fields = (patch: Partial<MuseFields> = {}): MuseFields => ({
  baseUrl: "",
  authMode: "apiKey",
  apiKey: "",
  model: "",
  ...patch,
});

describe("Muse Code provider form helpers", () => {
  it("writes an API key as a printf bearer command", () => {
    const config = composeMuseConfig(
      MUSE_EMPTY_CONFIG,
      fields({
        baseUrl: " https://api.meta.ai/v1 ",
        apiKey: " sk-test ",
        model: "muse-spark-1.3",
      }),
    );
    expect(config).toEqual({
      provider: "meta",
      model: "muse-spark-1.3",
      endpoint_transport: {
        base_url: "https://api.meta.ai/v1",
        auth: "command",
        bearer_command: ["printf", "%s", "sk-test"],
      },
    });
    expect(museApiKey(config)).toBe("sk-test");
  });

  it("uses the credential Muse stored when no key is saved in the card", () => {
    const config = composeMuseConfig(
      MUSE_EMPTY_CONFIG,
      fields({ baseUrl: "https://relay.example.com/v1", authMode: "stored" }),
    );
    expect(config.endpoint_transport).toEqual({
      base_url: "https://relay.example.com/v1",
      auth: "bearer",
    });
  });

  it("drops the endpoint when the address is blank and the model when empty", () => {
    const config = composeMuseConfig(
      {
        provider: "meta",
        model: "old",
        endpoint_transport: {
          base_url: "https://a.example/v1",
          auth: "bearer",
        },
      },
      fields({ baseUrl: "  " }),
    );
    expect(config).toEqual({ provider: "meta" });
  });

  it("keeps members the form does not edit", () => {
    const base = {
      provider: "meta",
      model_catalog: [{ model_id: "m" }],
      endpoint_transport: {
        base_url: "https://a.example/v1",
        auth: "bearer",
        extra: { keep: true },
      },
    };
    const config = composeMuseConfig(
      base,
      fields({ baseUrl: "https://b.example/v1", authMode: "stored" }),
    );
    expect(config.model_catalog).toEqual([{ model_id: "m" }]);
    expect(config.endpoint_transport).toEqual({
      base_url: "https://b.example/v1",
      auth: "bearer",
      extra: { keep: true },
    });
  });

  it("reads the quick fields back from a saved card", () => {
    expect(
      parseMuseFields({
        model: "m",
        endpoint_transport: {
          base_url: "https://a.example/v1",
          auth: "command",
          bearer_command: ["/usr/bin/printf", "%s", "k"],
        },
      }),
    ).toEqual({
      baseUrl: "https://a.example/v1",
      authMode: "apiKey",
      apiKey: "k",
      model: "m",
    });
    expect(parseMuseFields({})).toEqual({
      baseUrl: "",
      authMode: "stored",
      apiKey: "",
      model: "",
    });
    expect(
      museApiKey({
        endpoint_transport: { bearer_command: ["pass", "show", "muse"] },
      }),
    ).toBe("");
  });
});
