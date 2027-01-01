import { describe, expect, it } from "vitest";
import { providerPresets } from "@/config/claudeProviderPresets";
import { hasIcon } from "@/icons/extracted";
import { GPT_CONTEXT_WINDOW_CAP } from "@/lib/modelMetadata";
import type { Provider } from "@/types";
import { providerNeedsRouting } from "@/utils/providerCapabilities";

describe.each(["Kimi For Coding", "Kimi For Coding Global"])(
  "%s Provider Preset",
  (name) => {
    const kimiForCoding = providerPresets.find((p) => p.name === name);

    it("should be included", () => {
      expect(kimiForCoding).toBeDefined();
    });

    // CLAUDE_CODE_MAX_CONTEXT_TOKENS is ignored for claude-* model ids, so the
    // preset must route the endpoint's own model id for the context envs to bite
    it("should route k3.2-flash with the 1M marker on every tier", () => {
      const env = (kimiForCoding!.settingsConfig as any).env;
      expect(env).toMatchObject({
        ANTHROPIC_MODEL: "k3.2-flash[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "k3.2-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "k3.2-flash[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "k3.2-flash[1m]",
      });
    });

    // 预设直接钉值，不再暴露表单输入框；要调整的用户直接改 JSON 编辑框
    it("should pin the 1M context envs without exposing form fields", () => {
      const env = (kimiForCoding!.settingsConfig as any).env;
      expect(env.CLAUDE_CODE_MAX_CONTEXT_TOKENS).toBe("1048576");
      expect(env.CLAUDE_CODE_AUTO_COMPACT_WINDOW).toBe("1048576");
      expect(kimiForCoding!.templateValues).toBeUndefined();
    });
  },
);

describe("Codex Provider Preset", () => {
  const codex = providerPresets.find((p) => p.name === "Codex");

  it("should include the Codex preset", () => {
    expect(codex).toBeDefined();
  });

  // 预设直接钉 Codex 订阅目录的 272K 窗口（与 GPT_CONTEXT_WINDOW_CAP 一致），不暴露表单输入框
  it("should pin the Codex-catalog 272K window without exposing form fields", () => {
    const env = (codex!.settingsConfig as any).env;
    expect(env.CLAUDE_CODE_MAX_CONTEXT_TOKENS).toBe(
      String(GPT_CONTEXT_WINDOW_CAP),
    );
    expect(env.CLAUDE_CODE_AUTO_COMPACT_WINDOW).toBe(
      String(GPT_CONTEXT_WINDOW_CAP),
    );
    expect(codex!.templateValues).toBeUndefined();
  });
});

describe("OpenCode Go Provider Preset", () => {
  const openCodeGo = providerPresets.find((p) => p.name === "OpenCode Go");

  it("should use the documented Go Anthropic endpoint with AUTH_TOKEN", () => {
    expect(openCodeGo).toBeDefined();

    const env = (openCodeGo!.settingsConfig as any).env;
    expect(env).toMatchObject({
      ANTHROPIC_BASE_URL: "https://opencode.ai/inference/go/anthropic",
      ANTHROPIC_AUTH_TOKEN: "",
      ANTHROPIC_MODEL: "deepseek-v4.1-flash[1m]",
      ANTHROPIC_DEFAULT_HAIKU_MODEL: "deepseek-v4.1-flash[1m]",
      ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek-v4.1-flash[1m]",
      ANTHROPIC_DEFAULT_OPUS_MODEL: "deepseek-v4.1-flash[1m]",
    });
    expect(env).not.toHaveProperty("ANTHROPIC_API_KEY");
    // 原生 anthropic 直连的预设不写 apiFormat（缺省即免路由）
    expect(openCodeGo!.apiFormat).toBeUndefined();
    expect(openCodeGo!.apiKeyField).toBeUndefined();
  });

  it("should not require local routing in Claude Code", () => {
    const provider: Provider = {
      id: "opencode-go",
      name: openCodeGo!.name,
      category: openCodeGo!.category,
      settingsConfig: openCodeGo!.settingsConfig as Record<string, any>,
      meta: {
        apiFormat: openCodeGo!.apiFormat,
        apiKeyField: openCodeGo!.apiKeyField,
      },
    };

    expect(providerNeedsRouting("claude", provider)).toBe(false);
  });
});

describe("OpenCode Zen Provider Preset", () => {
  const openCodeZen = providerPresets.find((p) => p.name === "OpenCode Zen");

  it("should connect Claude models to Zen directly with AUTH_TOKEN", () => {
    expect(openCodeZen).toBeDefined();
    expect(openCodeZen!.family).toBe("opencode");

    const env = (openCodeZen!.settingsConfig as any).env;
    expect(env.ANTHROPIC_BASE_URL).toBe(
      "https://opencode.ai/inference/anthropic",
    );
    expect(env).toHaveProperty("ANTHROPIC_AUTH_TOKEN");
    expect(env).not.toHaveProperty("ANTHROPIC_API_KEY");
    expect(openCodeZen!.apiKeyField).toBeUndefined();
    expect(openCodeZen!.apiFormat).toBeUndefined();
    // 免费模型外部调用会被 403，默认模型不能是 *-free / big-pickle
    for (const key of [
      "ANTHROPIC_MODEL",
      "ANTHROPIC_DEFAULT_HAIKU_MODEL",
      "ANTHROPIC_DEFAULT_SONNET_MODEL",
      "ANTHROPIC_DEFAULT_OPUS_MODEL",
    ]) {
      expect(env[key]).toMatch(/^claude-/);
    }
  });
});

describe("AWS Bedrock Provider Presets", () => {
  const bedrockAksk = providerPresets.find(
    (p) => p.name === "AWS Bedrock (AKSK)",
  );

  it("should include AWS Bedrock (AKSK) preset", () => {
    expect(bedrockAksk).toBeDefined();
  });

  it("AKSK preset should have required AWS env variables", () => {
    const env = (bedrockAksk!.settingsConfig as any).env;
    expect(env).toHaveProperty("AWS_ACCESS_KEY_ID");
    expect(env).toHaveProperty("AWS_SECRET_ACCESS_KEY");
    expect(env).toHaveProperty("AWS_REGION");
    expect(env).toHaveProperty("CLAUDE_CODE_USE_BEDROCK", "1");
  });

  it("AKSK preset should have template values for AWS credentials", () => {
    expect(bedrockAksk!.templateValues).toBeDefined();
    expect(bedrockAksk!.templateValues!.AWS_ACCESS_KEY_ID).toBeDefined();
    expect(bedrockAksk!.templateValues!.AWS_SECRET_ACCESS_KEY).toBeDefined();
    expect(bedrockAksk!.templateValues!.AWS_REGION).toBeDefined();
    expect(bedrockAksk!.templateValues!.AWS_REGION.editorValue).toBe(
      "us-west-2",
    );
  });

  it("AKSK preset should have correct base URL template", () => {
    const env = (bedrockAksk!.settingsConfig as any).env;
    expect(env.ANTHROPIC_BASE_URL).toContain("bedrock-runtime");
    expect(env.ANTHROPIC_BASE_URL).toContain("${AWS_REGION}");
  });

  it("AKSK preset should have cloud_provider category", () => {
    expect(bedrockAksk!.category).toBe("cloud_provider");
  });

  it("AKSK preset should have Bedrock model as default", () => {
    const env = (bedrockAksk!.settingsConfig as any).env;
    expect(env.ANTHROPIC_MODEL).toContain("anthropic.claude");
  });

  const bedrockApiKey = providerPresets.find(
    (p) => p.name === "AWS Bedrock (API Key)",
  );

  it("should include AWS Bedrock (API Key) preset", () => {
    expect(bedrockApiKey).toBeDefined();
  });

  // Claude Code 只从 AWS_BEARER_TOKEN_BEDROCK 读 Bedrock API Key，顶层 apiKey 不生效
  it("API Key preset should carry the key in AWS_BEARER_TOKEN_BEDROCK", () => {
    const config = bedrockApiKey!.settingsConfig as any;
    expect(config).not.toHaveProperty("apiKey");
    expect(config.env).toHaveProperty("AWS_BEARER_TOKEN_BEDROCK", "");
    expect(config.env).toHaveProperty("AWS_REGION");
    expect(config.env).toHaveProperty("CLAUDE_CODE_USE_BEDROCK", "1");
  });

  it("API Key preset should NOT have AKSK env variables", () => {
    const env = (bedrockApiKey!.settingsConfig as any).env;
    expect(env).not.toHaveProperty("AWS_ACCESS_KEY_ID");
    expect(env).not.toHaveProperty("AWS_SECRET_ACCESS_KEY");
  });

  it("API Key preset should have template values for region only", () => {
    expect(bedrockApiKey!.templateValues).toBeDefined();
    expect(bedrockApiKey!.templateValues!.AWS_REGION).toBeDefined();
    expect(bedrockApiKey!.templateValues!.AWS_REGION.editorValue).toBe(
      "us-west-2",
    );
  });

  it("API Key preset should have cloud_provider category", () => {
    expect(bedrockApiKey!.category).toBe("cloud_provider");
  });
});

describe("Microsoft Foundry Provider Preset", () => {
  const foundry = providerPresets.find((p) => p.name === "Microsoft Foundry");

  it("lets the user fill the Azure resource name into the base URL", () => {
    const env = (foundry!.settingsConfig as any).env;
    expect(foundry!.templateValues!.AZURE_RESOURCE_NAME).toBeDefined();
    expect(env.ANTHROPIC_BASE_URL).toBe(
      "https://${AZURE_RESOURCE_NAME}.services.ai.azure.com/anthropic",
    );
  });

  // 官方文档的 API Key 走 x-api-key
  it("sends the key as x-api-key", () => {
    const env = (foundry!.settingsConfig as any).env;
    expect(foundry!.apiKeyField).toBe("ANTHROPIC_API_KEY");
    expect(env).toHaveProperty("ANTHROPIC_API_KEY", "");
    expect(env).not.toHaveProperty("ANTHROPIC_AUTH_TOKEN");
  });
});

describe("Genesis Claude Code preset", () => {
  const preset = providerPresets.find((p) => p.name === "Genesis");

  it("uses the Genesis logo", () => {
    expect(preset?.icon).toBe("genesis");
    expect(hasIcon("genesis")).toBe(true);
  });

  it("routes Claude Code through OpenAI Chat with a user-supplied bearer key", () => {
    expect(preset).toBeDefined();
    expect(preset!.category).toBe("aggregator");
    expect(preset!.apiFormat).toBe("openai_chat");
    expect(preset!.settingsConfig).toMatchObject({
      env: {
        ANTHROPIC_BASE_URL: "https://token.moi.matrixorigin.cn",
        ANTHROPIC_AUTH_TOKEN: "",
      },
    });

    const provider: Provider = {
      id: "genesis",
      name: preset!.name,
      category: preset!.category,
      settingsConfig: preset!.settingsConfig as Record<string, any>,
      meta: { apiFormat: preset!.apiFormat },
    };
    expect(providerNeedsRouting("claude", provider)).toBe(true);
  });

  it("starts with K3 and still discovers the account's chat model choices", () => {
    const env = (preset!.settingsConfig as any).env;
    expect(preset!.modelsUrl).toBe(
      "https://token.moi.matrixorigin.cn/v1/models?type=chat",
    );
    for (const key of [
      "ANTHROPIC_MODEL",
      "ANTHROPIC_DEFAULT_HAIKU_MODEL",
      "ANTHROPIC_DEFAULT_SONNET_MODEL",
      "ANTHROPIC_DEFAULT_OPUS_MODEL",
    ]) {
      expect(env).toHaveProperty(key, "kimi-k3");
    }
  });
});

describe("Kimi API 预设的 1M 窗口声明", () => {
  // Claude Code 对非 claude- 前缀 id 默认按 200K 自动压缩，K3.1 Pro 是 1M
  // 模型，四档 id 必须带 [1m] 标记（上游 31038e68 的约定）
  for (const name of ["Kimi", "Kimi Global"]) {
    it(`${name} 的四档模型都带 [1m]`, () => {
      const preset = providerPresets.find((p) => p.name === name);
      expect(preset).toBeDefined();
      const env = (preset!.settingsConfig as any).env;
      expect(env).toMatchObject({
        ANTHROPIC_MODEL: "kimi-k3.1-pro[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "kimi-k3.1-pro[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "kimi-k3.1-pro[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "kimi-k3.1-pro[1m]",
      });
    });
  }
});

describe("1M 模型预设的窗口声明", () => {
  const cases: Array<[string, string]> = [
    ["Volcengine Doubao", "doubao-seed-2-1-pro-260915[1m]"],
    ["Gemini Native", "gemini-4-hydrogen[1m]"],
    ["StepFun", "step-5[1m]"],
    ["StepFun en", "step-5[1m]"],
    ["Novita AI", "zai-org/glm-5.3[1m]"],
  ];

  for (const [name, model] of cases) {
    it(`${name} 的四档模型都带 [1m]`, () => {
      const preset = providerPresets.find((p) => p.name === name);
      const env = (preset!.settingsConfig as any).env;
      expect(env).toMatchObject({
        ANTHROPIC_MODEL: model,
        ANTHROPIC_DEFAULT_SONNET_MODEL: model,
        ANTHROPIC_DEFAULT_OPUS_MODEL: model,
      });
      // Haiku 档也指向同一 1M 模型（Novita 的 Haiku 是 1M 的 glm-5.3-flash）
      expect(env.ANTHROPIC_DEFAULT_HAIKU_MODEL).toMatch(/\[1m\]$/);
    });
  }

  it("AtlasCloud 用环境变量钉 1M（平台要求禁用 beta）", () => {
    const preset = providerPresets.find((p) => p.name === "AtlasCloud");
    const env = (preset!.settingsConfig as any).env;
    expect(env.CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS).toBe("1");
    expect(env.CLAUDE_CODE_MAX_CONTEXT_TOKENS).toBe("1000000");
    expect(env.CLAUDE_CODE_AUTO_COMPACT_WINDOW).toBe("1000000");
    expect(env.ANTHROPIC_MODEL).toBe("zai-org/glm-5.3");
  });
});

describe("Zhipu GLM 预设的档位分工", () => {
  for (const name of ["Zhipu GLM", "Zhipu GLM en"]) {
    it(`${name} 主档用 5.4、Haiku 档用 5.3-Flash`, () => {
      const preset = providerPresets.find((p) => p.name === name);
      const env = (preset!.settingsConfig as any).env;
      expect(env).toMatchObject({
        ANTHROPIC_MODEL: "glm-5.4[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "glm-5.4[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "glm-5.4[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "glm-5.3-flash[1m]",
      });
    });
  }
});

// 不写窗口时，旧版 Claude Code 对不认识的型号按 200K 算，新版（2.1.353 实测）按 1M 算：
// 上游没有 1M 就会一直不压缩，直到上游报错。
describe("非 1M 型号必须写明窗口", () => {
  it("没带 [1m] 的第三方型号都有 CLAUDE_CODE_MAX_CONTEXT_TOKENS", () => {
    // 这几家没带标记的型号上游就是 1M，按默认算没有问题
    const upstreamIs1M = [
      "TokenPlus",
      "Longcat",
      "MiniMax",
      "MiniMax en",
      "Genesis",
    ];
    const missing = providerPresets
      .filter((preset) => {
        const env = (preset.settingsConfig as any).env ?? {};
        return (
          !env.CLAUDE_CODE_MAX_CONTEXT_TOKENS &&
          Object.entries(env).some(
            ([key, value]) =>
              /^ANTHROPIC_.*MODEL$/.test(key) &&
              typeof value === "string" &&
              value !== "" &&
              !/claude/i.test(value) &&
              !value.endsWith("[1m]"),
          )
        );
      })
      .map((preset) => preset.name);
    expect(missing.sort()).toEqual([...upstreamIs1M].sort());
  });
});
