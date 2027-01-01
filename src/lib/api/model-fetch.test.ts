import { beforeAll, describe, it, expect, vi } from "vitest";
import { createInstance } from "i18next";
import zh from "@/i18n/locales/zh.json";
import { toast } from "@/lib/toast";
import {
  claudeModelFetchApiFormat,
  fetchModelsForConfig,
  modelFetchRequestHeaders,
  showFetchModelsError,
} from "./model-fetch";

const invoke = vi.hoisted(() => vi.fn().mockResolvedValue([]));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/toast", () => ({ toast: { error: vi.fn() } }));

describe("showFetchModelsError", () => {
  const i18n = createInstance();
  beforeAll(async () => {
    await i18n.init({ lng: "zh", resources: { zh: { translation: zh } } });
  });

  it("shows the provider reason before applying HTTP error heuristics", () => {
    showFetchModelsError("Model fetch failed: HTTP 403 租户权限不足", i18n.t);
    expect(toast.error).toHaveBeenLastCalledWith("HTTP 403 租户权限不足");
  });

  it.each([
    ["403", 'HTTP 403 Forbidden: <html lang="zh"><title>访问已被拦截</title>'],
    ["401", "HTTP 401 Unauthorized: \n<!DOCTYPE html><html>Login required"],
  ])(
    "reports an HTTP %s page without showing its contents",
    (status, error) => {
      showFetchModelsError(error, i18n.t);
      expect(toast.error).toHaveBeenLastCalledWith(
        i18n.t("providerForm.fetchModelsAccessDenied", { status }),
      );
    },
  );

  it.each([
    'HTTP 403 Forbidden: {"error":"Missing permission for <html>"}',
    "HTTP 401 Unauthorized: Invalid key",
    'HTTP 400 Bad Request: {"reason":"API_KEY_INVALID"}',
  ])("keeps the API key warning for %s", (error) => {
    showFetchModelsError(error, i18n.t);
    expect(toast.error).toHaveBeenLastCalledWith(
      zh.providerForm.fetchModelsAuthFailed,
    );
  });
});

describe("Genesis model discovery", () => {
  it.each([
    "https://token.moi.matrixorigin.cn",
    "https://token.moi.matrixorigin.cn/v1",
  ])("fetches current chat models for %s", async (baseUrl) => {
    await fetchModelsForConfig(baseUrl, "test-key");
    expect(invoke).toHaveBeenLastCalledWith("fetch_models_for_config", {
      baseUrl,
      apiKey: "test-key",
      isFullUrl: undefined,
      modelsUrl: "https://token.moi.matrixorigin.cn/v1/models?type=chat",
      customUserAgent: undefined,
      apiFormat: undefined,
      requestHeaders: undefined,
      includeNonChatModels: undefined,
    });
  });

  it("preserves an explicit catalog URL for other providers", async () => {
    await fetchModelsForConfig(
      "https://example.com/v1",
      "test-key",
      false,
      "https://example.com/custom-models",
    );
    expect(invoke).toHaveBeenLastCalledWith(
      "fetch_models_for_config",
      expect.objectContaining({
        modelsUrl: "https://example.com/custom-models",
      }),
    );
  });
});

describe("Tencent Token Plan model discovery", () => {
  it.each([
    "https://api.lkeap.cloud.tencent.com/plan/anthropic",
    "https://api.lkeap.cloud.tencent.com/plan/anthropic/",
    "https://api.lkeap.cloud.tencent.com/plan/v3",
    "https://tokenhub.tencentmaas.com/plan/anthropic",
    "https://tokenhub.tencentmaas.com/plan/anthropic/",
  ])("maps %s to tokenhub /plan/v3/models", async (baseUrl) => {
    await fetchModelsForConfig(baseUrl, "test-key");
    expect(invoke).toHaveBeenLastCalledWith(
      "fetch_models_for_config",
      expect.objectContaining({
        baseUrl,
        modelsUrl: "https://tokenhub.tencentmaas.com/plan/v3/models",
      }),
    );
  });

  it("does not override tokenhub /plan/v3 endpoint", async () => {
    const baseUrl = "https://tokenhub.tencentmaas.com/plan/v3";
    await fetchModelsForConfig(baseUrl, "test-key");
    expect(invoke).toHaveBeenLastCalledWith(
      "fetch_models_for_config",
      expect.objectContaining({
        baseUrl,
        modelsUrl: undefined,
      }),
    );
  });
});

describe("non-chat model filtering", () => {
  it("passes includeNonChatModels through to the backend", async () => {
    await fetchModelsForConfig(
      "https://example.com/v1",
      "test-key",
      undefined,
      undefined,
      undefined,
      { includeNonChatModels: true },
    );
    expect(invoke).toHaveBeenLastCalledWith(
      "fetch_models_for_config",
      expect.objectContaining({ includeNonChatModels: true }),
    );
  });
});

describe("modelFetchRequestHeaders", () => {
  it("合法的 Header 覆盖 JSON 原样转为请求头（键名归一为小写）", () => {
    expect(
      modelFetchRequestHeaders('{\n  "cf-aig-authorization": "secret"\n}'),
    ).toEqual({ "cf-aig-authorization": "secret" });
    expect(modelFetchRequestHeaders('{"X-Custom":"a","x-lower":"b"}')).toEqual({
      "x-custom": "a",
      "x-lower": "b",
    });
  });

  it("空覆盖不携带请求头", () => {
    expect(modelFetchRequestHeaders("")).toBeUndefined();
    expect(modelFetchRequestHeaders("   \n  ")).toBeUndefined();
    expect(modelFetchRequestHeaders("{}")).toBeUndefined();
  });

  it("JSON 非法或结构不符合时静默回退（不阻断取模型）", () => {
    expect(modelFetchRequestHeaders("not json")).toBeUndefined();
    expect(modelFetchRequestHeaders('["array"]')).toBeUndefined();
    expect(modelFetchRequestHeaders('{"Name": 1}')).toBeUndefined();
    expect(modelFetchRequestHeaders('{"Bad Name!": "v"}')).toBeUndefined();
    expect(
      modelFetchRequestHeaders('{"dup": "a", "DUP": "b"}'),
    ).toBeUndefined();
  });

  it("本地代理托管头不允许借道模型列表请求", () => {
    expect(
      modelFetchRequestHeaders('{"authorization": "Bearer x"}'),
    ).toBeUndefined();
    expect(modelFetchRequestHeaders('{"x-api-key": "k"}')).toBeUndefined();
  });
});

describe("claudeModelFetchApiFormat", () => {
  it("sends Gemini Native catalogs with the Google API-key header", () => {
    expect(claudeModelFetchApiFormat("gemini_native")).toBe(
      "google-generative-ai",
    );
  });

  it.each(["anthropic", "openai_chat", "openai_responses", undefined])(
    "keeps the default Bearer catalog request for %s",
    (format) => {
      expect(claudeModelFetchApiFormat(format)).toBeUndefined();
    },
  );
});
