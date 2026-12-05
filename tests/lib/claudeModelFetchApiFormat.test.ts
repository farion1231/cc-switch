import { describe, expect, it } from "vitest";
import { claudeModelFetchApiFormat } from "@/lib/api/model-fetch";

describe("claudeModelFetchApiFormat", () => {
  it("Gemini Native 用 Google 的 API Key 头", () => {
    expect(claudeModelFetchApiFormat("gemini_native")).toBe(
      "google-generative-ai",
    );
    expect(
      claudeModelFetchApiFormat("gemini_native", "ANTHROPIC_API_KEY"),
    ).toBe("google-generative-ai");
  });

  it("Anthropic 格式 + ANTHROPIC_API_KEY 走 x-api-key（#3738）", () => {
    expect(claudeModelFetchApiFormat("anthropic", "ANTHROPIC_API_KEY")).toBe(
      "anthropic-messages",
    );
  });

  it("ANTHROPIC_AUTH_TOKEN 和其余格式保持 Bearer", () => {
    expect(
      claudeModelFetchApiFormat("anthropic", "ANTHROPIC_AUTH_TOKEN"),
    ).toBeUndefined();
    expect(claudeModelFetchApiFormat("anthropic")).toBeUndefined();
    expect(
      claudeModelFetchApiFormat("openai_chat", "ANTHROPIC_API_KEY"),
    ).toBeUndefined();
  });
});
