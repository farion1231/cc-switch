import type { ReactNode } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import { useAccountQuotaPlans } from "@/components/quota/quotaRegistry";
import { useQuotaPlan } from "@/lib/query/accountPlans";
import { quotaViewScenario } from "../utils/quotaView";

function setup() {
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
}

describe("useAccountQuotaPlans", () => {
  it("reads each account's plan from its quota cache", () => {
    const { client, wrapper } = setup();
    const { result } = renderHook(
      () => useAccountQuotaPlans("codex", ["a", "b"]),
      { wrapper },
    );
    expect(result.current).toEqual({});

    act(() => {
      client.setQueryData(
        ["codex_oauth", "quota", "a"],
        quotaViewScenario("codexCredits"),
      );
      client.setQueryData(
        ["codex_oauth", "quota", "b"],
        quotaViewScenario("agyTiers"),
      );
    });
    expect(result.current).toEqual({ a: "Plus" });
  });

  it("keeps the last plan when a refresh fails", () => {
    const { client, wrapper } = setup();
    const { result } = renderHook(() => useAccountQuotaPlans("xai", ["a"]), {
      wrapper,
    });
    const put = (view: unknown) =>
      act(() => client.setQueryData(["xai_oauth", "quota", "a"], view));
    put(quotaViewScenario("codexCredits"));
    put(quotaViewScenario("failedWithMessage"));
    expect(result.current).toEqual({ a: "Plus" });

    // 查成功但没带套餐：不再显示旧的
    put(quotaViewScenario("agyTiers"));
    expect(result.current).toEqual({});
  });

  // 没查到沿用上次的套餐，查成功但没带套餐、或还没查过（null）就不显示
  it("reads the plan from a cached presentation and keeps it across a failed refresh", () => {
    const { client, wrapper } = setup();
    const key = ["subscription", "quota", "codex"];
    const { result } = renderHook(() => useQuotaPlan(key), { wrapper });
    const put = (view: unknown) => act(() => client.setQueryData(key, view));

    put(quotaViewScenario("codexCredits"));
    expect(result.current).toBe("Plus");
    put(quotaViewScenario("loginExpired"));
    expect(result.current).toBe("Plus");
    put(quotaViewScenario("notSignedIn"));
    expect(result.current).toBe("Plus");
    // 瞬时失败后照常画着上一次的结果：套餐就是那份结果里的
    put({
      ...quotaViewScenario("claudeTiers"),
      stale: true,
      failure: { kind: "transient", message: null },
    });
    expect(result.current).toBe("Max");
    put(quotaViewScenario("emptySuccess"));
    expect(result.current).toBeNull();
    put(quotaViewScenario("codexCredits"));
    put(null);
    expect(result.current).toBeNull();
  });

  // 套餐名在各种形状的原始结果里位置不同，后端的展示模型统一放在 planName
  it("reads the plan of every shape from the same place", () => {
    const { client, wrapper } = setup();
    client.setQueryData(
      ["copilot", "quota", "a"],
      quotaViewScenario("copilotAllCounted"),
    );
    client.setQueryData(
      ["workbuddy-account-quota", "w"],
      quotaViewScenario("workbuddyStaleNotRunning"),
    );
    client.setQueryData(
      ["codebuddy_oauth", "quota", "c", "zh"],
      quotaViewScenario("codebuddyPaid"),
    );
    const plans = (
      service: "copilot" | "workbuddy" | "codebuddy",
      id: string,
    ) =>
      renderHook(() => useAccountQuotaPlans(service, [id]), { wrapper }).result
        .current;
    expect(plans("copilot", "a")).toEqual({ a: "Pro+" });
    // 显示的是上一次的结果（WorkBuddy 没在运行）：套餐照写
    expect(plans("workbuddy", "w")).toEqual({ w: "专业版" });
    // CodeBuddy 的套餐名分语言，键里带着界面语言
    expect(plans("codebuddy", "c")).toEqual({ c: "专业版" });
  });

  it("clears the displayed plan when the quota query is reset while keeping last plan on failure", () => {
    const { client, wrapper } = setup();
    const key = ["codex_oauth", "quota", "acct"];
    client.setQueryData(key, quotaViewScenario("codexCredits"));
    const { result } = renderHook(() => useQuotaPlan(key), { wrapper });
    expect(result.current).toBe("Plus");

    act(() => {
      client.setQueryData(key, quotaViewScenario("loginExpired"));
    });
    expect(result.current).toBe("Plus");

    act(() => {
      void client.resetQueries({ queryKey: key });
    });
    expect(result.current).toBeNull();
  });
});
