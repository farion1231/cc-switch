import { describe, expect, it } from "vitest";
import { claudeDesktopProviderPresets } from "@/config/claudeDesktopProviderPresets";

describe("Claude Desktop OpenCode Go 预设", () => {
  const preset = claudeDesktopProviderPresets.find(
    (item) => item.name === "OpenCode Go",
  );
  const legacy = claudeDesktopProviderPresets.find(
    (item) => item.name === "OpenCode Go (V1)",
  );

  it("V2 走官方文档列出的 /inference/go/anthropic", () => {
    expect(preset?.baseUrl).toBe("https://opencode.ai/inference/go/anthropic");
    expect(preset).toMatchObject({
      family: "opencode",
      planKey: "coding",
      versionKey: "v2",
    });
  });

  it("V1 保留旧 /zen/go 并用 x-api-key 兼容头", () => {
    expect(legacy?.baseUrl).toBe("https://opencode.ai/zen/go");
    expect(legacy).toMatchObject({
      family: "opencode",
      planKey: "coding",
      versionKey: "v1",
      apiKeyField: "ANTHROPIC_API_KEY",
    });
  });
});

describe("Claude Desktop Command Code 预设", () => {
  const preset = claudeDesktopProviderPresets.find(
    (item) => item.name === "Command Code",
  );

  it("与 Claude Code 预设一致，经路由按 OpenAI Chat 转发", () => {
    expect(preset?.baseUrl).toBe("https://api.commandcode.ai/provider");
    expect(preset?.mode).toBe("proxy");
    expect(preset?.apiFormat).toBe("openai_chat");
    expect(preset?.modelRoutes?.[0]?.upstreamModel).toBe(
      "deepseek/deepseek-v4.1-flash",
    );
  });
});
