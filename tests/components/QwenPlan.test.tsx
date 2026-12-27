import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import UsageScriptModal from "@/components/UsageScriptModal";
import { subscriptionApi } from "@/lib/api/subscription";
import { usageApi } from "@/lib/api/usage";
import { usageKeys } from "@/lib/query/usage";
import zh from "@/i18n/locales/zh.json";
import type { Provider, UsageData, UsageScript } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/providers/ProviderActions", () => ({
  ProviderActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/components/JsonEditor", () => ({ default: () => null }));
vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    children,
    footer,
  }: {
    children: React.ReactNode;
    footer: React.ReactNode;
  }) => (
    <>
      {children}
      {footer}
    </>
  ),
}));

const i18n = createInstance();
beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "zh",
    resources: { zh: { translation: zh } },
    interpolation: { escapeValue: false },
  });
});
afterEach(() => {
  vi.restoreAllMocks();
});

const script: UsageScript = {
  enabled: true,
  language: "javascript",
  code: "",
  templateType: "token_plan",
  codingPlanProvider: "qwen_token_plan",
};
const provider: Provider = {
  id: "qwen-test",
  name: "Example",
  category: "custom",
  settingsConfig: {
    env: {
      ANTHROPIC_BASE_URL:
        "https://token-plan.maas.qianwenaiapi.com/apps/anthropic",
      ANTHROPIC_AUTH_TOKEN: "mock-inference-key",
    },
  },
  meta: { usage_script: script },
};
function usage(used = 91.2345): UsageData {
  return {
    planName: "monthly",
    total: 100,
    unit: "%",
    used,
    remaining: 100 - used,
    extra: "2030-02-15T01:23:45Z",
  };
}

function card(item: UsageData, quotaDisplay = "left", enabled = true) {
  const client = createTestQueryClient();
  client.setQueryDefaults(["settings"], { staleTime: Infinity });
  client.setQueryData(["settings"], { quotaDisplay });
  client.setQueryDefaults(usageKeys.script(provider.id, "claude"), {
    staleTime: Infinity,
  });
  client.setQueryData(usageKeys.script(provider.id, "claude"), {
    success: true,
    data: [item],
  });
  return render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <ProviderCard
          provider={{
            ...provider,
            meta: { usage_script: { ...script, enabled } },
          }}
          appId="claude"
          isCurrent
          presentation={{ chips: [], buttons: [] }}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onConfigureUsage={vi.fn()}
          onOpenWebsite={vi.fn()}
          onDuplicate={vi.fn()}
        />
      </QueryClientProvider>
    </I18nextProvider>,
  );
}

function dialog(saved = script, connected = false) {
  const client = createTestQueryClient();
  const onSave = vi.fn();
  vi.spyOn(subscriptionApi, "qwenPlanConnected").mockResolvedValue(connected);
  const view = render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{ ...provider, meta: { usage_script: saved } }}
          appId="claude"
          isOpen
          onClose={vi.fn()}
          onSave={onSave}
        />
      </QueryClientProvider>
    </I18nextProvider>,
  );
  return { ...view, onSave, client };
}

describe("Native Qwen Token Plan", () => {
  it.each([false, true])(
    "keeps a new authorization only after saving (save=%s)",
    async (save) => {
      const login = vi
        .spyOn(subscriptionApi, "qwenPlanLogin")
        .mockResolvedValue();
      const cancel = vi
        .spyOn(subscriptionApi, "qwenPlanDisconnect")
        .mockResolvedValue();
      vi.spyOn(subscriptionApi, "qwenPlanUsage").mockResolvedValue({
        success: true,
        data: [usage()],
      });
      const { unmount } = dialog({
        ...script,
        accessKeyId: "old-id",
        secretAccessKey: "old-secret",
      });
      await userEvent.click(screen.getByText(zh.usageScript.qwenUseBrowser));
      await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
      await screen.findByRole("meter");
      if (save)
        await userEvent.click(screen.getByText(zh.usageScript.saveConfig));
      unmount();
      if (save) expect(cancel).not.toHaveBeenCalled();
      else
        expect(cancel).toHaveBeenCalledWith(
          "claude",
          provider.id,
          login.mock.calls[0][2],
        );
    },
  );
  it.each([false, true])(
    "handles a late save result after the dialog closes (success=%s)",
    async (success) => {
      const login = vi
        .spyOn(subscriptionApi, "qwenPlanLogin")
        .mockResolvedValue();
      const disconnect = vi
        .spyOn(subscriptionApi, "qwenPlanDisconnect")
        .mockResolvedValue();
      vi.spyOn(subscriptionApi, "qwenPlanUsage").mockResolvedValue({
        success: true,
        data: [usage()],
      });
      const { onSave, unmount } = dialog({
        ...script,
        accessKeyId: "old-id",
        secretAccessKey: "old-secret",
      });
      let resolve!: (value: boolean) => void;
      const saving = new Promise<boolean>((done) => {
        resolve = done;
      });
      onSave.mockReturnValue(saving);
      await userEvent.click(screen.getByText(zh.usageScript.qwenUseBrowser));
      await userEvent.click(await screen.findByText(zh.usageScript.qwenLogin));
      await screen.findByRole("meter");
      await userEvent.click(screen.getByText(zh.usageScript.saveConfig));
      expect(onSave).toHaveBeenCalledOnce();
      unmount();
      expect(disconnect).not.toHaveBeenCalled();
      resolve(success);
      await saving;
      if (success) expect(disconnect).not.toHaveBeenCalled();
      else
        await waitFor(() =>
          expect(disconnect).toHaveBeenCalledWith(
            "claude",
            provider.id,
            login.mock.calls[0][2],
          ),
        );
    },
  );

  it.each([
    ["left", "剩余 8.8%", 8.7655],
    ["used", "已用 91.2%", 91.2345],
  ] as const)(
    "shows only the %s percentage and local reset on the card",
    (mode, label, percent) => {
      const { container } = card(usage(), mode);
      expect(screen.getByText(label)).toBeInTheDocument();
      expect(container.textContent).not.toMatch(/Credits|≈|估算|极快|偏快/);
      const meter = screen.getByRole("meter", {
        name: zh.subscription.monthly,
      });
      expect(meter).toHaveAttribute("aria-valuetext", label);
      expect(Number(meter.getAttribute("aria-valuenow"))).toBeCloseTo(
        percent,
        4,
      );
      expect(container.querySelector("time")).toHaveAttribute(
        "datetime",
        "2030-02-15T01:23:45.000Z",
      );
    },
  );

  it("refreshes the native card without a second inline quota column", async () => {
    const query = vi.spyOn(usageApi, "query").mockResolvedValue({
      success: true,
      data: [usage(50)],
    });
    const { container } = card(usage());
    expect(container.textContent?.match(/8\.8%/g)).toHaveLength(1);
    await userEvent.click(
      screen.getByRole("button", { name: zh.subscription.refresh }),
    );
    await screen.findByText("剩余 50%");
    expect(container.textContent).not.toMatch(/Credits|≈/);
    expect(query).toHaveBeenCalledWith(provider.id, "claude");
    expect(query).toHaveBeenCalledTimes(1);
  });

  it.each([undefined, "invalid", "0", '{"qwenPlanCredits":8000}'])(
    "omits an unavailable or unrecognized reset (%s) without leaking metadata",
    (extra) => {
      const { container } = card({ ...usage(), extra });
      expect(screen.getByText("剩余 8.8%")).toBeInTheDocument();
      expect(screen.getByRole("meter")).toBeInTheDocument();
      expect(container.querySelector("time")).toBeNull();
      expect(container.textContent).not.toMatch(/Credits|8000|≈|Invalid Date/);
    },
  );

  it.each([
    [99.99, "剩余 <0.1%"],
    [0.01, "剩余 >99.9%"],
    [100, "剩余 0%"],
    [0, "剩余 100%"],
  ] as const)(
    "keeps near-limit and exact percentages distinct (%s)",
    (used, label) => {
      card(usage(used));
      expect(screen.getByText(label)).toBeInTheDocument();
      expect(screen.getByRole("meter")).toHaveAttribute(
        "aria-valuetext",
        label,
      );
    },
  );

  it("does not fall back to a stale balance from a different provider", () => {
    const { container } = card({
      ...usage(),
      unit: "Credits",
      remaining: 12345,
    });
    expect(container.textContent).not.toMatch(/Credits|12345/);
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
  });

  it("does not render a cached plan after the script has been disabled", () => {
    card(usage(), "left", false);
    expect(screen.queryByRole("meter")).not.toBeInTheDocument();
  });

  it("signs in only on click and saves no account secrets or inference key", async () => {
    const login = vi
      .spyOn(subscriptionApi, "qwenPlanLogin")
      .mockResolvedValue();
    const query = vi
      .spyOn(subscriptionApi, "qwenPlanUsage")
      .mockResolvedValue({ success: true, data: [usage()] });
    const { onSave } = dialog();
    expect(screen.queryByPlaceholderText("LTAI...")).not.toBeInTheDocument();
    expect(login).not.toHaveBeenCalled();
    await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
    await screen.findByRole("meter");
    expect(screen.queryByText(/Credits|≈|估算/)).not.toBeInTheDocument();
    expect(login).toHaveBeenCalledWith(
      "claude",
      provider.id,
      expect.stringMatching(/^[0-9a-f-]{36}$/),
    );
    expect(query).toHaveBeenCalledWith("claude", provider.id);
    await userEvent.click(screen.getByText(zh.usageScript.saveConfig));
    const saved = onSave.mock.calls[0][0];
    expect(saved.codingPlanProvider).toBe("qwen_token_plan");
    expect(JSON.stringify(saved)).not.toMatch(
      /accessKeyId|secretAccessKey|apiKey|accessToken|mock-inference|qwenPlanCredits/,
    );
  });

  it("cancels the exact pending flow on closing without querying usage", async () => {
    const login = vi
      .spyOn(subscriptionApi, "qwenPlanLogin")
      .mockImplementation(() => new Promise(() => {}));
    const cancel = vi
      .spyOn(subscriptionApi, "qwenPlanDisconnect")
      .mockResolvedValue();
    const query = vi.spyOn(subscriptionApi, "qwenPlanUsage");
    const { unmount } = dialog();
    await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
    await screen.findByRole("status");
    unmount();
    expect(cancel).toHaveBeenCalledWith(
      "claude",
      provider.id,
      login.mock.calls[0][2],
    );
    expect(query).not.toHaveBeenCalled();
  });

  it("disconnects and removes the previous result from the card cache", async () => {
    const disconnect = vi
      .spyOn(subscriptionApi, "qwenPlanDisconnect")
      .mockResolvedValue();
    const { client } = dialog(script, true);
    const key = usageKeys.script(provider.id, "claude");
    client.setQueryData(key, { success: true, data: [usage()] });
    await userEvent.click(
      await screen.findByText(zh.usageScript.qwenDisconnect),
    );
    expect(disconnect).toHaveBeenCalledWith("claude", provider.id, undefined);
    await waitFor(() =>
      expect(client.getQueryData(key)).toEqual({
        success: false,
        error: "qwenSignInRequired",
      }),
    );
  });

  it("clears saved RAM credentials on choosing browser sign-in", async () => {
    const { onSave } = dialog({
      ...script,
      accessKeyId: "example",
      secretAccessKey: "example-secret",
    });
    await userEvent.click(screen.getByText(zh.usageScript.qwenUseBrowser));
    await userEvent.click(screen.getByText(zh.usageScript.saveConfig));
    expect(JSON.stringify(onSave.mock.calls)).not.toContain("example-secret");
  });
});
