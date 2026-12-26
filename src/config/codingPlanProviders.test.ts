import { describe, it, expect } from "vitest";
import {
  detectCodingPlanProvider,
  extractBaseUrlForUsageDetection,
  injectCodingPlanUsageScript,
} from "./codingPlanProviders";

// codex 预设的 config 由 generateThirdPartyConfig 生成，这里取其等效形态
const OPENCODE_GO_CODEX_TOML = `model_provider = "custom"
model = "glm-5.2"
model_reasoning_effort = "high"

[model_providers.custom]
name = "opencode_go"
base_url = "https://opencode.ai/zen/go/v1"
wire_api = "responses"
requires_openai_auth = true`;

describe("detectCodingPlanProvider (OpenCode Go)", () => {
  it("matches both base variants across apps", () => {
    // claude-desktop 预设是 /inference/go/anthropic，codex/opencode/pi 是
    // /inference/go/v1；旧入口 /zen/go[/v1] 仍可用，同样命中
    expect(
      detectCodingPlanProvider("https://opencode.ai/inference/go/anthropic"),
    ).toBe("opencode_go");
    expect(
      detectCodingPlanProvider("https://opencode.ai/inference/go/v1"),
    ).toBe("opencode_go");
    expect(detectCodingPlanProvider("https://opencode.ai/zen/go")).toBe(
      "opencode_go",
    );
    expect(detectCodingPlanProvider("https://opencode.ai/zen/go/v1")).toBe(
      "opencode_go",
    );
  });

  it("does not match OpenCode Zen (pay-as-you-go, no usage API)", () => {
    expect(detectCodingPlanProvider("https://opencode.ai/zen/v1")).toBeNull();
    expect(
      detectCodingPlanProvider("https://opencode.ai/inference/v1"),
    ).toBeNull();
  });
});

describe("detectCodingPlanProvider (Ollama Cloud)", () => {
  it.each([
    "https://ollama.com",
    "https://ollama.com/v1",
    "https://OLLAMA.com/",
  ])("recognizes Ollama Cloud for %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBe("ollama_cloud");
  });

  it.each([
    "http://localhost:11434",
    "http://127.0.0.1:11434/v1",
    "https://ollama.com.example.com/v1",
    "https://proxy.example.com/ollama.com/v1",
  ])("ignores local Ollama and look-alike hosts such as %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBeNull();
  });
});

describe("detectCodingPlanProvider (Xiaomi MiMo)", () => {
  it.each([
    "https://token-plan-cn.xiaomimimo.com/anthropic",
    "https://token-plan-cn.xiaomimimo.com/v1",
  ])("recognizes the MiMo Token Plan for %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBe("mimo");
  });

  it.each([
    "https://api.xiaomimimo.com/anthropic",
    "https://relay.example.com/token-plan-cn.xiaomimimo.com/v1",
  ])("ignores pay-as-you-go and relay URLs such as %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBeNull();
  });
});

describe("detectCodingPlanProvider (MiniMax)", () => {
  it.each([
    "https://api.minimax.cn/v1",
    "https://api.minimaxi.com/v1",
    "https://api.minimax.io/v1",
    "https://API.MINIMAX.CN/anthropic",
  ])("recognizes the MiniMax usage provider for %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBe("minimax");
  });

  it.each([
    "https://api.minimax.cn.example.com/v1",
    "https://proxy.example.com/api.minimax.io/v1",
  ])("ignores look-alike MiniMax hosts such as %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBeNull();
  });
});

describe("extractBaseUrlForUsageDetection", () => {
  it("reads env.ANTHROPIC_BASE_URL for claude and claude-desktop", () => {
    const config = {
      env: { ANTHROPIC_BASE_URL: "https://opencode.ai/zen/go" },
    };
    expect(extractBaseUrlForUsageDetection("claude", config)).toBe(
      "https://opencode.ai/zen/go",
    );
    expect(extractBaseUrlForUsageDetection("claude-desktop", config)).toBe(
      "https://opencode.ai/zen/go",
    );
  });

  it("reads base_url from the codex TOML config", () => {
    expect(
      extractBaseUrlForUsageDetection("codex", {
        auth: { OPENAI_API_KEY: "" },
        config: OPENCODE_GO_CODEX_TOML,
      }),
    ).toBe("https://opencode.ai/zen/go/v1");
  });

  it("reads options.baseURL for opencode and baseUrl for pi", () => {
    expect(
      extractBaseUrlForUsageDetection("opencode", {
        options: { baseURL: "https://opencode.ai/zen/go/v1" },
      }),
    ).toBe("https://opencode.ai/zen/go/v1");
    expect(
      extractBaseUrlForUsageDetection("pi", {
        baseUrl: "https://opencode.ai/zen/go/v1",
      }),
    ).toBe("https://opencode.ai/zen/go/v1");
    // Oh My Pi reads the same camelCase field shape as Pi; without this case
    // the dialog cannot auto-pick a template from an omp provider's base URL.
    expect(
      extractBaseUrlForUsageDetection("omp", {
        baseUrl: "https://opencode.ai/zen/go/v1",
      }),
    ).toBe("https://opencode.ai/zen/go/v1");
  });

  it("reads the remaining apps' native base URL fields", () => {
    const kimi = "https://api.kimi.com/coding/v1";
    expect(
      extractBaseUrlForUsageDetection("gemini", {
        env: { GOOGLE_GEMINI_BASE_URL: kimi },
      }),
    ).toBe(kimi);
    expect(
      extractBaseUrlForUsageDetection("grokbuild", {
        config: `[models]\ndefault = "k"\n\n[model.k]\nmodel = "kimi-for-coding"\nbase_url = "${kimi}"\n`,
      }),
    ).toBe(kimi);
    expect(extractBaseUrlForUsageDetection("hermes", { base_url: kimi })).toBe(
      kimi,
    );
    expect(extractBaseUrlForUsageDetection("openclaw", { baseUrl: kimi })).toBe(
      kimi,
    );
    expect(
      extractBaseUrlForUsageDetection("mcode", { options: { baseURL: kimi } }),
    ).toBe(kimi);
  });

  it("returns null for unknown apps", () => {
    expect(
      extractBaseUrlForUsageDetection("unknown", { baseUrl: "https://x" }),
    ).toBeNull();
  });
});

type TestProvider = {
  settingsConfig?: Record<string, any>;
  meta?: Record<string, any>;
};

describe("options.baseURL apps", () => {
  it("reads DeepSeek Harness and ZCode cards like OpenCode", () => {
    for (const appId of ["dsh", "zcode"]) {
      expect(
        extractBaseUrlForUsageDetection(appId, {
          options: { baseURL: "https://open.bigmodel.cn/api/anthropic" },
        }),
      ).toBe("https://open.bigmodel.cn/api/anthropic");
    }
    // ZCode 是智谱的客户端：GLM Coding Plan 卡新建时就要自动开额度
    const zcode = injectCodingPlanUsageScript("zcode", {
      settingsConfig: {
        kind: "anthropic",
        options: { baseURL: "https://open.bigmodel.cn/api/anthropic" },
      },
    }) as TestProvider;
    expect(zcode.meta?.usage_script).toMatchObject({
      enabled: true,
      templateType: "token_plan",
      codingPlanProvider: "zhipu",
    });
  });
});

describe("injectCodingPlanUsageScript", () => {
  const inject = (appId: string, provider: TestProvider) =>
    injectCodingPlanUsageScript(appId, provider);
  const expectInjected = (provider: TestProvider) => {
    expect(provider.meta?.usage_script).toMatchObject({
      enabled: true,
      templateType: "token_plan",
      codingPlanProvider: "opencode_go",
    });
  };

  it("injects OpenCode Go for every app that ships its preset", () => {
    expectInjected(
      inject("claude", {
        settingsConfig: {
          env: { ANTHROPIC_BASE_URL: "https://opencode.ai/zen/go" },
        },
      }),
    );
    expectInjected(
      inject("claude-desktop", {
        settingsConfig: {
          env: { ANTHROPIC_BASE_URL: "https://opencode.ai/zen/go" },
        },
      }),
    );
    expectInjected(
      inject("codex", {
        settingsConfig: { config: OPENCODE_GO_CODEX_TOML },
      }),
    );
    expectInjected(
      inject("opencode", {
        settingsConfig: {
          options: { baseURL: "https://opencode.ai/zen/go/v1" },
        },
      }),
    );
    expectInjected(
      inject("pi", {
        settingsConfig: { baseUrl: "https://opencode.ai/zen/go/v1" },
      }),
    );
  });

  it("keeps the existing claude behavior for other coding plans", () => {
    const injected = inject("claude", {
      settingsConfig: {
        env: { ANTHROPIC_BASE_URL: "https://api.kimi.com/coding/v1" },
      },
    });
    expect(injected.meta?.usage_script?.codingPlanProvider).toBe("kimi");
  });

  it("injects Kimi for the global (kimi.ai) host in every shape", () => {
    // 「Kimi For Coding Global」预设的海外端点；Claude Code 式写法带尾斜杠、
    // 不带 /v1，kimi app 预设带 /v1，都要认出同一个套餐供应商
    for (const baseUrl of [
      "https://api.kimi.ai/coding",
      "https://api.kimi.ai/coding/",
      "https://api.kimi.ai/coding/v1",
    ]) {
      expect(
        inject("claude", {
          settingsConfig: { env: { ANTHROPIC_BASE_URL: baseUrl } },
        }).meta?.usage_script,
      ).toMatchObject({ enabled: true, codingPlanProvider: "kimi" });
    }
    expect(
      inject("kimi", {
        settingsConfig: {
          provider: { type: "kimi", base_url: "https://api.kimi.ai/coding/v1" },
        },
      }).meta?.usage_script,
    ).toMatchObject({ enabled: true, codingPlanProvider: "kimi" });
    // 近似 host 不注入
    expect(
      inject("claude", {
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://api.kimi.ai.evil.example/coding",
          },
        },
      }).meta?.usage_script,
    ).toBeUndefined();
  });

  it("injects every coding plan for non-claude apps", () => {
    expect(
      inject("opencode", {
        settingsConfig: {
          options: { baseURL: "https://open.bigmodel.cn/api/anthropic" },
        },
      }).meta?.usage_script,
    ).toMatchObject({ enabled: true, codingPlanProvider: "zhipu" });
    expect(
      inject("hermes", {
        settingsConfig: { base_url: "https://api.kimi.com/coding/v1" },
      }).meta?.usage_script,
    ).toMatchObject({ enabled: true, codingPlanProvider: "kimi" });
  });

  it("keeps ZenMux claude-only", () => {
    const settingsConfig = { options: { baseURL: "https://zenmux.ai/api/v1" } };
    expect(
      inject("opencode", { settingsConfig }).meta?.usage_script,
    ).toBeUndefined();
  });

  it("preselects Volcengine without enabling it (needs AccessKey first)", () => {
    expect(
      inject("opencode", {
        settingsConfig: {
          options: { baseURL: "https://ark.cn-beijing.volces.com/api/plan/v3" },
        },
      }).meta?.usage_script,
    ).toMatchObject({
      enabled: false,
      templateType: "token_plan",
      codingPlanProvider: "volcengine",
    });
    expect(
      inject("claude", {
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL: "https://ark.cn-beijing.volces.com/api/coding",
          },
        },
      }).meta?.usage_script,
    ).toMatchObject({ enabled: false, codingPlanProvider: "volcengine" });
  });

  it("preselects Qwen Token Plan without enabling it (needs AccessKey first)", () => {
    expect(
      inject("opencode", {
        settingsConfig: {
          options: {
            baseURL:
              "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/v1",
          },
        },
      }).meta?.usage_script,
    ).toMatchObject({
      enabled: false,
      templateType: "token_plan",
      codingPlanProvider: "qwen_token_plan",
    });
    expect(
      inject("claude", {
        settingsConfig: {
          env: {
            ANTHROPIC_BASE_URL:
              "https://token-plan.cn-beijing.maas.aliyuncs.com/apps/anthropic",
          },
        },
      }).meta?.usage_script,
    ).toMatchObject({ enabled: false, codingPlanProvider: "qwen_token_plan" });
  });

  it("never overwrites an existing usage_script", () => {
    const provider: TestProvider = {
      settingsConfig: {
        env: { ANTHROPIC_BASE_URL: "https://opencode.ai/zen/go" },
      },
      meta: { usage_script: { enabled: false, templateType: "custom" } },
    };
    expect(inject("claude", provider).meta?.usage_script).toEqual({
      enabled: false,
      templateType: "custom",
    });
  });
});

describe("detectCodingPlanProvider (Qwen Token Plan)", () => {
  it.each([
    "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
    "https://token-plan.maas.qianwenaiapi.com/apps/anthropic",
    "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1",
  ])("recognizes domestic Qwen Token Plan for %s", (baseUrl) => {
    expect(detectCodingPlanProvider(baseUrl)).toBe("qwen_token_plan");
  });

  it.each([
    "https://token-plan.cn-hangzhou.maas.aliyuncs.com/v1",
    "https://token-plan.ap-southeast-1.maas.aliyuncs.com/v1",
    "https://token-plan.maas.qwencloudapi.com/v1",
    "https://dashscope.aliyuncs.com/compatible-mode/v1",
    "https://relay.example.com/token-plan.maas.qianwenaiapi.com/v1",
    "https://token-plan.maas.qianwenaiapi.com.example.com/v1",
  ])(
    "ignores international / relay / look-alike hosts such as %s",
    (baseUrl) => {
      expect(detectCodingPlanProvider(baseUrl)).toBeNull();
    },
  );
});
