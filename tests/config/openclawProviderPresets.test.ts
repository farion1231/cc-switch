import { describe, expect, it } from "vitest";
import { providerPresets } from "@/config/claudeProviderPresets";
import {
  openclawProviderPresets,
  rebaseOpenClawSuggestedDefaults,
  savedOpenClawModelIds,
} from "@/config/openclawProviderPresets";

describe("rebaseOpenClawSuggestedDefaults", () => {
  it("registers the models saved in the form, keeping preset aliases", () => {
    const preset = openclawProviderPresets.find(
      (item) => item.name === "OpenRouter",
    );

    const defaults = rebaseOpenClawSuggestedDefaults(
      preset!.suggestedDefaults!,
      "my-or",
      ["anthropic/claude-sonnet-5.5", "stealth/ox-alpha"],
    );

    expect(defaults.modelCatalog).toEqual({
      "my-or/anthropic/claude-sonnet-5.5": { alias: "Sonnet" },
      "my-or/stealth/ox-alpha": {},
    });
    expect(defaults.model).toEqual({
      primary: "my-or/anthropic/claude-sonnet-5.5",
      fallbacks: [],
    });

    const kept = rebaseOpenClawSuggestedDefaults(
      preset!.suggestedDefaults!,
      "my-or",
      [
        "stealth/ox-alpha",
        "anthropic/claude-sonnet-5.5",
        "anthropic/claude-opus-5.5",
      ],
    );
    expect(kept.model).toEqual({
      primary: "my-or/anthropic/claude-opus-5.5",
      fallbacks: ["my-or/anthropic/claude-sonnet-5.5"],
    });
  });
});

// 国内千问AI平台 Token Plan：OpenClaw 只能走 compatible-mode 的 OpenAI 兼容层
// （#10542：预设在 /apps/anthropic 上发请求一律 404）。Claude 系客户端仍用
// Anthropic 网关，所以这条地址只改 OpenClaw 侧。
const QIANWEN_TOKEN_PLAN_BASE_URL =
  "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1";

describe("千问AI平台 Token Plan preset", () => {
  it("routes the OpenClaw preset through the compatible-mode endpoint", () => {
    const preset = openclawProviderPresets.find(
      (item) => item.name === "千问AI平台 Token Plan",
    );
    expect(preset).toBeDefined();
    expect(preset?.settingsConfig.baseUrl).toBe(QIANWEN_TOKEN_PLAN_BASE_URL);
    // 协议必须跟着端点一起换：anthropic-messages 会把 /v1/messages 拼在
    // /compatible-mode/v1 后面，照样 404
    expect(preset?.settingsConfig.api).toBe("openai-completions");
    expect(preset?.templateValues?.baseUrl.placeholder).toBe(
      QIANWEN_TOKEN_PLAN_BASE_URL,
    );
    expect(preset?.templateValues?.baseUrl.defaultValue).toBe(
      QIANWEN_TOKEN_PLAN_BASE_URL,
    );
  });

  it("leaves the other OpenClaw Qianwen/QwenCloud presets untouched", () => {
    const payg = openclawProviderPresets.find(
      (item) => item.name === "千问AI平台",
    );
    expect(payg?.settingsConfig.baseUrl).toBe(
      "https://maas.qianwenaiapi.com/compatible-mode/v1",
    );
    expect(payg?.settingsConfig.api).toBe("openai-completions");

    const qwenCloudTokenPlan = openclawProviderPresets.find(
      (item) => item.name === "QwenCloud Token Plan",
    );
    expect(qwenCloudTokenPlan?.settingsConfig.baseUrl).toBe(
      "https://token-plan.maas.qwencloudapi.com/apps/anthropic/v1",
    );
    expect(qwenCloudTokenPlan?.settingsConfig.api).toBe("anthropic-messages");
  });

  it("leaves the Claude Code preset on the Anthropic gateway", () => {
    const preset = providerPresets.find(
      (item) => item.name === "千问AI平台 Token Plan",
    );
    expect(preset).toBeDefined();

    const env = (preset?.settingsConfig as { env: Record<string, string> }).env;
    expect(env.ANTHROPIC_BASE_URL).toBe(
      "https://token-plan.maas.qianwenaiapi.com/apps/anthropic",
    );
  });
});

describe("savedOpenClawModelIds", () => {
  it("keeps only the non-empty model ids that were saved", () => {
    expect(
      savedOpenClawModelIds(
        JSON.stringify({ models: [{ id: "a" }, { id: " " }, { name: "b" }] }),
      ),
    ).toEqual(["a"]);
    expect(savedOpenClawModelIds("{}")).toEqual([]);
    expect(savedOpenClawModelIds("null")).toEqual([]);
  });
});
