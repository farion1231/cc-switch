import { describe, expect, it } from "vitest";
import {
  MUSE_CUSTOM_CONFIG,
  composeMuseConfig,
  museApiKey,
  museKeyOptional,
  parseMuseFields,
  type MuseFields,
  type MuseSettingsConfig,
} from "@/components/providers/forms/helpers/museFormUtils";

const fields = (patch: Partial<MuseFields> = {}): MuseFields => ({
  apiKey: "",
  baseUrl: "",
  model: "",
  ...patch,
});

describe("Muse Code provider form helpers", () => {
  it("writes an API key as a printf bearer command", () => {
    const config = composeMuseConfig(
      MUSE_CUSTOM_CONFIG,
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

  it("keeps a key typed before the address", () => {
    const config = composeMuseConfig(
      MUSE_CUSTOM_CONFIG,
      fields({ apiKey: "sk-test" }),
    );
    expect(museApiKey(config)).toBe("sk-test");
    expect(museKeyOptional(config)).toBe(false);
  });

  it("leaves a credential the card does not hold alone", () => {
    for (const transport of [
      { base_url: "https://a.example/v1", auth: "bearer" },
      {
        base_url: "https://a.example/v1",
        auth: "command",
        bearer_command: ["pass", "show", "muse"],
      },
    ]) {
      const base: MuseSettingsConfig = { endpoint_transport: transport };
      expect(museKeyOptional(base)).toBe(true);
      expect(
        composeMuseConfig(base, fields({ baseUrl: "https://b.example/v1" }))
          .endpoint_transport,
      ).toEqual({ ...transport, base_url: "https://b.example/v1" });
      expect(
        composeMuseConfig(base, fields({ apiKey: "k" })).endpoint_transport
          ?.bearer_command,
      ).toEqual(["printf", "%s", "k"]);
    }
  });

  it("does not invent an endpoint for an official card", () => {
    expect(
      composeMuseConfig({ provider: "meta", model: "old" }, fields()),
    ).toEqual({ provider: "meta" });
  });

  it("keeps members the form does not edit", () => {
    const config = composeMuseConfig(
      {
        provider: "meta",
        model_catalog: [{ model_id: "m" }],
        endpoint_transport: {
          base_url: "https://a.example/v1",
          auth: "bearer",
          extra: { keep: true },
        },
      },
      fields({ baseUrl: "https://b.example/v1" }),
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
    ).toEqual({ apiKey: "k", baseUrl: "https://a.example/v1", model: "m" });
    expect(parseMuseFields({})).toEqual(fields());
  });
});
