import type { ReactNode } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import UsageScriptModal from "@/components/UsageScriptModal";
import type { SubscriptionQuota } from "@/types/subscription";
import { resolveDisplayUsage, KEEP_LAST_GOOD_MS } from "@/lib/query/queries";
import { toast } from "@/lib/toast";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: ReactNode;
    footer?: ReactNode;
  }) =>
    isOpen ? (
      <div>
        <div>{children}</div>
        <div>{footer}</div>
      </div>
    ) : null,
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea data-testid="usage-script-code" value={value} readOnly />
  ),
}));

describe("DSH quota cache failure isolation", () => {
  it.each([
    "failure",
    "empty",
    "throw",
    "success",
    "expired",
    "unauthorized",
  ] as const)(
    "preserves good data on %s and updates only successful quotas",
    async (scenario) => {
      const { subscriptionApi } = await import("@/lib/api/subscription");
      const good: SubscriptionQuota = {
        tool: "codex",
        credentialStatus: "valid",
        credentialMessage: null,
        success: true,
        tiers: [{ name: "weekly", utilization: 42, resetsAt: null }],
        extraUsage: null,
        error: null,
        queriedAt: 1,
      };
      const failed = {
        ...good,
        success: false,
        tiers: [],
        error: "API error (HTTP 503)",
        queriedAt: 2,
      };
      const next: SubscriptionQuota = {
        ...good,
        queriedAt: 2,
        tiers: [{ name: "weekly", utilization: 43, resetsAt: null }],
      };
      const successToast = vi.spyOn(toast, "success").mockClear();
      const errorToast = vi.spyOn(toast, "error").mockClear();
      const request = vi.spyOn(subscriptionApi, "getDshCodexQuota");
      const definitive: SubscriptionQuota = {
        ...failed,
        credentialStatus: scenario === "expired" ? "expired" : "valid",
        error: "API error (HTTP 401)",
      };
      if (scenario === "expired" || scenario === "unauthorized")
        request.mockResolvedValue(definitive);
      else if (scenario === "throw")
        request.mockRejectedValue(new Error("temporary network error"));
      else
        request.mockResolvedValue(
          scenario === "success"
            ? next
            : scenario === "empty"
              ? { ...good, tiers: [] }
              : failed,
        );
      const client = createTestQueryClient();
      const key = ["dsh_codex_oauth", "quota", "fixture-account"];
      const savedAt = Date.now() - 1000;
      client.setQueryData(key, good, { updatedAt: savedAt });
      try {
        render(
          <QueryClientProvider client={client}>
            <UsageScriptModal
              provider={{
                id: "openai-codex",
                name: "Codex",
                settingsConfig: {},
                meta: {
                  authBinding: {
                    source: "managed_account",
                    authProvider: "codex_oauth",
                    accountId: "fixture-account",
                  },
                  usage_script: {
                    enabled: true,
                    language: "javascript",
                    code: "",
                    templateType: "official_subscription",
                  },
                },
              }}
              appId="dsh"
              isOpen
              onClose={() => {}}
              onSave={() => {}}
            />
          </QueryClientProvider>,
        );
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.testScript" }),
        );
        expect(request).toHaveBeenCalledWith("fixture-account");
        expect(client.getQueryData(key)).toEqual(
          scenario === "success"
            ? next
            : scenario === "empty"
              ? { ...good, tiers: [] }
              : ["expired", "unauthorized"].includes(scenario)
                ? definitive
                : good,
        );
        const state = client.getQueryState<SubscriptionQuota>(key)!;
        if (["failure", "throw"].includes(scenario)) {
          expect(state.status).toBe("error");
          expect(state.dataUpdatedAt).toBe(savedAt);
          expect(
            resolveDisplayUsage(
              state.data,
              state.dataUpdatedAt,
              null,
              savedAt + KEEP_LAST_GOOD_MS + 1,
              { rejected: true },
            ).data,
          ).toBeUndefined();
        }
        if (scenario === "empty") {
          expect(successToast).toHaveBeenCalled();
          expect(errorToast).not.toHaveBeenCalled();
        }
      } finally {
        successToast.mockRestore();
        errorToast.mockRestore();
        request.mockRestore();
      }
    },
  );
});
