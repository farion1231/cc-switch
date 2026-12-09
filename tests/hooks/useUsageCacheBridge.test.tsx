import type { ReactNode } from "react";
import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import { subscriptionKeys } from "@/lib/query/subscription";
import { usageKeys } from "@/lib/query/usage";
import { createTestQueryClient } from "../utils/testQueryClient";
import { quotaViewScenario } from "../utils/quotaView";

const events = vi.hoisted(() => ({
  handler: undefined as ((payload: unknown) => void) | undefined,
}));
vi.mock("@/hooks/useTauriEvent", () => ({
  useTauriEvent: (_name: string, handler: (payload: unknown) => void) => {
    events.handler = handler;
  },
}));

function mountBridge(): QueryClient {
  const client = createTestQueryClient();
  renderHook(() => useUsageCacheBridge(), {
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });
  return client;
}

const emit = (payload: unknown) => events.handler?.(payload);

// 托盘触发的刷新不经前端：后端按来源键通知，桥把结果写进界面对应的查询缓存。
describe("useUsageCacheBridge", () => {
  beforeEach(() => {
    events.handler = undefined;
  });

  // 客户端登录的额度界面缓存的是展示模型：事件里带着后端替这个键算好的那份，原样写进去
  it("syncs a client-login quota view to the app's subscription query", () => {
    const client = mountBridge();
    const view = quotaViewScenario("claudeTiers");
    emit({
      kind: "subscription",
      key: { kind: "clientLogin", app: "claude" },
      view,
    });
    expect(client.getQueryData(subscriptionKeys.quota("claude"))).toEqual(view);
    expect(
      client.getQueryData(subscriptionKeys.quota("codex")),
    ).toBeUndefined();
  });

  // 托盘替界面查的时候不问套餐名：新模型没带、缓存里那份有，就留着缓存里的；没查到的
  // 模型照写（界面跟着收掉旧数字），套餐不往失败的模型上补
  it("keeps the cached plan name when a client-login view arrives without one", () => {
    const client = mountBridge();
    const key = { kind: "clientLogin", app: "claude" };
    client.setQueryData(
      subscriptionKeys.quota("claude"),
      quotaViewScenario("claudeTiers"),
    );
    const withoutPlan = {
      ...quotaViewScenario("codexCredits"),
      planName: null,
    };
    emit({ kind: "subscription", key, view: withoutPlan });
    expect(client.getQueryData(subscriptionKeys.quota("claude"))).toEqual({
      ...withoutPlan,
      planName: "Max",
    });

    const expired = quotaViewScenario("loginExpired");
    emit({ kind: "subscription", key, view: expired });
    expect(client.getQueryData(subscriptionKeys.quota("claude"))).toEqual(
      expired,
    );
  });

  // 账号的额度界面缓存的也是展示模型，按账号 id 存：绑了这个号的卡片、跟默认账号走到这个
  // 号的卡片、授权中心的账号行读的是同一条
  it.each([
    ["codex", ["codex_oauth", "quota", "acct-1"], "codexCredits"],
    ["xai", ["xai_oauth", "quota", "acct-1"], "claudeTiers"],
    ["claude", ["claude_official", "quota", "acct-1"], "claudeTiers"],
    ["agy", ["agy_oauth", "quota", "acct-1"], "agyTiers"],
    ["kimi", ["kimi_oauth", "quota", "acct-1"], "kimiTiers"],
    ["copilot", ["copilot", "quota", "acct-1"], "copilotPro"],
    ["workbuddy", ["workbuddy-account-quota", "acct-1"], "workbuddyFresh"],
  ] as const)(
    "syncs a %s account's view to its account query",
    (service, queryKey, scenario) => {
      const client = mountBridge();
      const view = quotaViewScenario(scenario);
      emit({
        kind: view.shape,
        key: { kind: "account", service, accountId: "acct-1" },
        view,
      });
      expect(client.getQueryData(queryKey)).toEqual(view);
      expect(client.getQueryCache().getAll()).toHaveLength(1);
    },
  );

  it("keeps the cached plan name when the tray's result has none", () => {
    const client = mountBridge();
    const key = ["xai_oauth", "quota", "acct-1"];
    client.setQueryData(key, quotaViewScenario("claudeTiers"));
    const account = { kind: "account", service: "xai", accountId: "acct-1" };

    const fresh = { ...quotaViewScenario("codexCredits"), planName: null };
    emit({ kind: "subscription", key: account, view: fresh });
    expect(client.getQueryData(key)).toEqual({ ...fresh, planName: "Max" });

    // 没查到的结果不带着旧套餐名
    const failed = quotaViewScenario("loginExpired");
    emit({ kind: "subscription", key: account, view: failed });
    expect(client.getQueryData(key)).toEqual(failed);
  });

  // 按供应商存的键（第三方余额 / 套餐 / 自定义脚本）：模型写进那张卡的额度缓存，键里的
  // 应用和供应商就是那张卡
  it("syncs a script view to the card its provider key names", () => {
    const client = mountBridge();
    const view = quotaViewScenario("scriptMultiPlan");
    emit({
      kind: "script",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      appType: "claude",
      providerId: "relay",
      view,
    });
    expect(client.getQueryData(usageKeys.script("relay", "claude"))).toEqual(
      view,
    );
    expect(client.getQueryCache().getAll()).toHaveLength(1);

    // 没查到的也照写：卡片跟着写出原因
    const failed = quotaViewScenario("scriptFailed");
    emit({
      kind: "script",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      view: failed,
    });
    expect(client.getQueryData(usageKeys.script("relay", "claude"))).toEqual(
      failed,
    );
  });

  // 没查到的通知也写（各账号服务一样）：后端只为确定性的失败发通知，卡片跟着收掉旧数字、
  // 写出原因——登录过期后不再一直显示过期前的额度
  it("replaces the cached Copilot view when the notification carries a failure", () => {
    const client = mountBridge();
    const cached = quotaViewScenario("copilotPro");
    client.setQueryData(["copilot", "quota", "gh-1"], cached);
    client.setQueryData(["copilot", "quota", "gh-2"], cached);
    const failed = quotaViewScenario("copilotLoginExpired");
    emit({
      kind: "copilot",
      key: { kind: "account", service: "copilot", accountId: "gh-1" },
      appType: "claude",
      providerId: "copilot-card",
      view: failed,
    });
    expect(client.getQueryData(["copilot", "quota", "gh-1"])).toEqual(failed);
    // 别的账号的不动；也不写按卡片缓存的脚本结果
    expect(client.getQueryData(["copilot", "quota", "gh-2"])).toEqual(cached);
    expect(
      client.getQueryData(usageKeys.script("copilot-card", "claude")),
    ).toBeUndefined();
  });

  it("ignores results it has no query for", () => {
    const client = mountBridge();
    // 事件不再带原始结果：没带模型的通知什么都不写
    emit({
      kind: "script",
      key: { kind: "provider", app: "claude", providerId: "relay" },
      appType: "claude",
      providerId: "relay",
      data: { success: true, data: [{ remaining: 5, unit: "USD" }] },
    });
    // CodeBuddy 的缓存键带着界面语言（套餐名分语言），后端不知道：不写
    emit({
      kind: "codebuddy",
      key: { kind: "account", service: "codebuddy", accountId: "cb-1" },
      view: quotaViewScenario("codebuddyPaid"),
    });
    // 没带模型、没带键的通知
    emit({
      kind: "subscription",
      key: { kind: "account", service: "codex", accountId: "acct-1" },
    });
    emit({ kind: "subscription", view: quotaViewScenario("claudeTiers") });
    emit({
      kind: "script",
      appType: "codex",
      providerId: "card",
      view: quotaViewScenario("scriptBalance"),
    });
    expect(client.getQueryCache().getAll()).toHaveLength(0);
  });
});
