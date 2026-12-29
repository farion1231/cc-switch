import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ProviderCard } from "@/components/providers/ProviderCard";
import UsageFooter from "@/components/UsageFooter";
import UsageScriptModal from "@/components/UsageScriptModal";
import { subscriptionApi } from "@/lib/api/subscription";
import { usageApi } from "@/lib/api/usage";
import { usageKeys } from "@/lib/query/usage";
import { acceptScriptGeneration, resetScriptUsage } from "@/lib/query/queries";
import { toast } from "@/lib/toast";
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
  vi.useRealTimers();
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

function card(
  item: UsageData | UsageData[] | { error: string },
  quotaDisplay = "left",
  enabled = true,
  quotaPaceDisplay = "all",
  saved = script,
  appId: "claude" | "pi" = "claude",
) {
  const client = createTestQueryClient();
  client.setQueryDefaults(["settings"], { staleTime: Infinity });
  client.setQueryData(["settings"], { quotaDisplay, quotaPaceDisplay });
  client.setQueryDefaults(usageKeys.script(provider.id, appId), {
    staleTime: Infinity,
  });
  client.setQueryData(
    usageKeys.script(provider.id, appId),
    "error" in item
      ? { success: false, error: item.error }
      : { success: true, data: Array.isArray(item) ? item : [item] },
  );
  const onConfigureUsage = vi.fn();
  const row = {
    ...provider,
    settingsConfig:
      appId === "pi"
        ? {
            baseUrl:
              "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
            apiKey: "mock-pi",
          }
        : provider.settingsConfig,
    meta: { usage_script: { ...saved, enabled } },
  };
  const view = render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <ProviderCard
          provider={row}
          appId={appId}
          isCurrent
          presentation={{ chips: [], buttons: [] }}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onConfigureUsage={onConfigureUsage}
          onOpenWebsite={vi.fn()}
          onDuplicate={vi.fn()}
        />
      </QueryClientProvider>
    </I18nextProvider>,
  );
  return { ...view, client, row, onConfigureUsage };
}

function dialog(
  saved = script,
  connected = false,
  client = createTestQueryClient(),
) {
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
  const legacy = { ...script, codingPlanProvider: undefined };

  it("refetches an open Pi card after native key rotation and restores its sign-in shortcut", async () => {
    const query = vi.spyOn(usageApi, "query").mockResolvedValue({
      success: false,
      error: "qwenSignInRequired",
    });
    const { row, client, onConfigureUsage } = card(
      usage(42),
      "left",
      true,
      "all",
      { ...legacy, autoQueryInterval: 0 },
      "pi",
    );
    expect(
      screen.getByTitle(new RegExp(zh.quota.clickToRefresh)),
    ).toHaveTextContent("剩余 58%");
    expect(query).not.toHaveBeenCalled();
    await act(async () => resetScriptUsage(client, row.id, "pi"));
    expect(query).toHaveBeenCalledOnce();
    expect(query).toHaveBeenCalledWith(row.id, "pi");
    await userEvent.click(
      await screen.findByRole("button", { name: zh.usageScript.qwenLogin }),
    );
    expect(onConfigureUsage).toHaveBeenCalledWith(row);
  });

  it("localizes a legacy plan login error and opens usage settings on the original card", async () => {
    const login = vi
      .spyOn(subscriptionApi, "qwenPlanLogin")
      .mockResolvedValue();
    const { row, client, onConfigureUsage, rerender } = card(
      { error: "qwenSignInRequired" },
      "left",
      true,
      "all",
      legacy,
    );
    await userEvent.click(
      screen.getByRole("button", { name: zh.usageScript.qwenLogin }),
    );
    expect(onConfigureUsage).toHaveBeenCalledWith(row);
    expect(login).not.toHaveBeenCalled();
    rerender(
      <I18nextProvider i18n={i18n}>
        <QueryClientProvider client={client}>
          <UsageFooter
            provider={row}
            providerId={row.id}
            appId="claude"
            usageEnabled
          />
        </QueryClientProvider>
      </I18nextProvider>,
    );
    expect(
      screen.getByText(zh.usageScript.qwenSignInRequired),
    ).toBeInTheDocument();
    expect(screen.queryByText("qwenSignInRequired")).toBeNull();
  });

  it.each([
    [99.99, "left", "剩余 <0.1%"],
    [100, "left", "剩余 0%"],
    [42.34, "left", "剩余 57.7%"],
    [42.34, "used", "已用 42.3%"],
  ] as const)("formats legacy usage %s in %s mode", (used, mode, label) => {
    card(usage(used), mode, true, "all", {
      ...legacy,
      accessKeyId: "mock-ak",
      secretAccessKey: "mock-sk",
    });
    expect(
      screen.getByTitle(new RegExp(zh.quota.clickToRefresh)),
    ).toHaveTextContent(label);
  });

  it.each(["kimi", "unknown", ""])(
    "does not offer Qwen login for an explicit %j selection",
    (id) => {
      const { unmount } = card(
        { error: "qwenSignInRequired" },
        "left",
        true,
        "all",
        {
          ...script,
          codingPlanProvider: id,
        },
      );
      expect(screen.queryByText(zh.usageScript.qwenLogin)).toBeNull();
      unmount();
      dialog({ ...script, codingPlanProvider: id });
      expect(screen.queryByText(zh.usageScript.qwenLogin)).toBeNull();
      expect(subscriptionApi.qwenPlanConnected).not.toHaveBeenCalled();
    },
  );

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
    ["left", "每月剩余 4.7%"],
    ["used", "每月已用 95.3%"],
  ] as const)(
    "uses the shared %s quota column, countdown and hover details",
    (mode, label) => {
      vi.useFakeTimers({ toFake: ["Date"] });
      vi.setSystemTime(new Date("2030-02-08T05:23:45Z"));
      const item = usage(95.2822);
      const { container } = card(item, mode);
      const column = screen.getByTitle(new RegExp(zh.quota.clickToRefresh));
      expect(column.tagName).toBe("BUTTON");
      expect(column).toHaveTextContent(label);
      expect(column).toHaveTextContent("6d20h");
      expect(column.title).toContain(
        new Date(item.extra!).toLocaleString("zh", { hour12: false }),
      );
      expect(column.title).toContain("时间进度");
      expect(column.title).toContain("刚刚更新");
      expect(container.querySelectorAll("[data-quota-row]")).toHaveLength(1);
      expect(screen.queryByRole("meter")).not.toBeInTheDocument();
      expect(container.innerHTML).not.toMatch(/Credits|≈|估算/);
    },
  );

  it("honors the global pace setting without hiding the reset", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2030-02-08T05:23:45Z"));
    card(usage(), "left", true, "off");
    const column = screen.getByTitle(new RegExp(zh.quota.clickToRefresh));
    expect(column).toHaveTextContent("6d20h");
    expect(column.title).not.toContain("时间进度");
    expect(column).not.toHaveTextContent(/极快|偏快/);
  });

  it("refreshes once by clicking the inline percentage", async () => {
    const query = vi.spyOn(usageApi, "query").mockResolvedValue({
      success: true,
      data: [usage(50)],
    });
    const { container } = card(usage());
    expect(container.textContent?.match(/8\.8%/g)).toHaveLength(1);
    await userEvent.click(screen.getByText("8.8%"));
    await screen.findByText("50%");
    expect(container.textContent).not.toMatch(/Credits|≈/);
    expect(query).toHaveBeenCalledWith(provider.id, "claude");
    expect(query).toHaveBeenCalledTimes(1);
  });

  it.each([
    undefined,
    "invalid",
    "0",
    "2030-99-99T01:23:45Z",
    '{"planLabel":"Credits 8000","resetsAt":"2030-02-15T01:23:45Z"}',
  ])(
    "omits an unavailable or unrecognized reset (%s) without leaking metadata",
    (extra) => {
      const { container } = card({ ...usage(), extra });
      const column = screen.getByTitle(new RegExp(zh.quota.clickToRefresh));
      expect(column).toHaveTextContent("每月剩余 8.8%");
      expect(column.title).not.toContain(zh.usageScript.resetDate);
      expect(container.innerHTML).not.toMatch(/Credits|8000|≈|Invalid Date/);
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
      expect(
        screen.getByTitle(new RegExp(zh.quota.clickToRefresh)),
      ).toHaveTextContent(label);
    },
  );

  it("uses the native two-row layout for three windows and ignores unrelated balances", () => {
    const { container } = card([
      { ...usage(10.1), planName: "five_hour" },
      { ...usage(45.2), planName: "weekly_limit" },
      usage(95.3),
      { ...usage(), unit: "Credits", remaining: 12345 },
    ]);
    expect(container.querySelectorAll("[data-quota-row]")).toHaveLength(2);
    const column = screen.getByTitle(new RegExp(zh.quota.clickToRefresh));
    expect(column).toHaveTextContent("89.9%");
    expect(column).toHaveTextContent("54.8%");
    expect(column).toHaveTextContent("4.7%");
    expect(column.outerHTML).not.toMatch(/Credits|12345/);
  });

  it.each([NaN, Infinity, -1, 101])("rejects invalid usage %s", (used) => {
    card(usage(used));
    expect(screen.getByText(zh.quota.failed)).toBeInTheDocument();
  });

  it("does not fall back to a stale balance from a different provider", () => {
    const { container } = card({
      ...usage(),
      unit: "Credits",
      remaining: 12345,
    });
    expect(container.textContent).not.toMatch(/Credits|12345/);
    expect(screen.getByText(zh.quota.failed)).toBeInTheDocument();
  });

  it("does not render a cached plan after the script has been disabled", () => {
    const { container } = card(usage(), "left", false);
    expect(container.querySelector("[data-quota-row]")).toBeNull();
    expect(container.textContent).not.toContain("8.8%");
  });

  it("refreshes a saved browser plan through the native card and tray query without saving", async () => {
    const saved = { ...legacy, autoQueryInterval: 0 };
    const next = { success: true, data: [usage(25)] };
    const read = vi.spyOn(usageApi, "query").mockResolvedValue(next);
    const preview = vi
      .spyOn(subscriptionApi, "qwenPlanUsage")
      .mockResolvedValue(next);
    const { client, container } = card(usage(42), "left", true, "all", saved);
    const modal = dialog(saved, true, client);
    await screen.findByText(zh.usageScript.qwenConnected);
    await userEvent.click(screen.getByText(zh.subscription.refresh));
    await waitFor(() => expect(container).toHaveTextContent("剩余 75%"));
    modal.unmount();
    expect(modal.onSave).not.toHaveBeenCalled();
    expect(read).toHaveBeenCalledOnce();
    expect(read).toHaveBeenCalledWith(provider.id, "claude");
    expect(preview).not.toHaveBeenCalled();
  });

  it("signs in only on click and saves no account secrets or inference key", async () => {
    const login = vi
      .spyOn(subscriptionApi, "qwenPlanLogin")
      .mockResolvedValue();
    const query = vi
      .spyOn(usageApi, "query")
      .mockResolvedValue({ success: true, data: [usage()] });
    const { client, onSave } = dialog();
    const key = usageKeys.script(provider.id, "claude");
    expect(client.getQueryState(key)).toBeUndefined();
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
    expect(query).toHaveBeenCalledWith(provider.id, "claude");
    expect(client.getQueryData(key)).toEqual({
      success: true,
      data: [usage()],
    });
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
    const savedRead = vi.spyOn(usageApi, "query");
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
    expect(savedRead).not.toHaveBeenCalled();
  });

  it.each([
    ["qwenNoPlan", "qwenNoPlan"],
    ["unexpected failure", "qwenNetwork"],
  ] as const)(
    "drops the old quota on %s after signing in without saving",
    async (cause, error) => {
      vi.spyOn(subscriptionApi, "qwenPlanLogin").mockResolvedValue();
      const query = vi.spyOn(usageApi, "query");
      // The native saved query resolves deterministic failures and rejects transport errors.
      if (cause === "qwenNoPlan")
        query.mockResolvedValue({ success: false, error });
      else query.mockRejectedValue(cause);
      const untouched = { success: true, data: [usage(81)] };
      const saved = { ...script, autoQueryInterval: 0 };
      const { client, container } = card(usage(42), "left", true, "all", saved);
      client.setDefaultOptions({ queries: { retry: 1 } });
      const other = usageKeys.script(provider.id, "pi");
      client.setQueryData(other, untouched);
      const modal = dialog(saved, false, client);
      expect(container).toHaveTextContent("剩余 58%");
      await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
      await waitFor(() =>
        expect(modal.container).toHaveTextContent(zh.usageScript[error]),
      );
      modal.unmount();
      expect(modal.onSave).not.toHaveBeenCalled();
      const state = client.getQueryState(
        usageKeys.script(provider.id, "claude"),
      );
      if (cause === "qwenNoPlan")
        expect(state?.data).toEqual({ success: false, error });
      else {
        expect(state?.data).toBeUndefined();
        expect(state?.error).toBe(error);
      }
      await waitFor(() =>
        expect(container).toHaveTextContent(zh.usageScript[error]),
      );
      expect(container).not.toHaveTextContent("剩余 58%");
      expect(client.getQueryData(other)).toEqual(untouched);
      expect(query).toHaveBeenCalledOnce();
    },
  );

  it.each([true, false])(
    "keeps the current quota on a network failure without a new session (connected=%s)",
    async (connected) => {
      vi.spyOn(subscriptionApi, "qwenPlanLogin").mockRejectedValue(
        "qwenNetwork",
      );
      const read = vi.spyOn(usageApi, "query").mockRejectedValue("qwenNetwork");
      const { client } = dialog(script, connected);
      const key = usageKeys.script(provider.id, "claude");
      const previous = { success: true, data: [usage()] };
      client.setQueryData(key, previous);
      await userEvent.click(
        await screen.findByText(
          connected ? zh.subscription.refresh : zh.usageScript.qwenLogin,
        ),
      );
      await screen.findByText(zh.usageScript.qwenNetwork);
      expect(read).toHaveBeenCalledTimes(connected ? 1 : 0);
      expect(client.getQueryData(key)).toEqual(previous);
    },
  );

  it.each([
    { next: { success: true, data: [usage(25)] }, text: "剩余 75%" },
    { next: { success: false, error: "HTTP 503" }, text: "HTTP 503" },
    {
      next: { success: false, error: "qwenSignInRequired" },
      text: zh.usageScript.qwenLogin,
    },
  ])(
    "keeps the new card read alive after closing and shows $text without the old fallback",
    async ({ next, text }) => {
      const old = { success: true, data: [usage(42)] };
      let finish!: (value: typeof old) => void;
      const oldRead = new Promise<typeof old>((resolve) => {
        finish = resolve;
      });
      let finishNew!: (value: typeof next) => void;
      const newRead = new Promise<typeof next>((resolve) => {
        finishNew = resolve;
      });
      const read = vi
        .spyOn(usageApi, "query")
        .mockReturnValueOnce(oldRead)
        .mockReturnValueOnce(newRead);
      vi.spyOn(subscriptionApi, "qwenPlanLogin").mockResolvedValue();
      const saved = { ...script, autoQueryInterval: 0 };
      const { client, container } = card(usage(42), "left", true, "all", saved);
      const key = usageKeys.script(provider.id, "claude");
      const pending = client.refetchQueries({ queryKey: key, exact: true });
      const modal = dialog(saved, false, client);
      await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
      await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
      expect(client.getQueryData(key)).toBeUndefined();
      modal.unmount();
      expect(read).toHaveBeenLastCalledWith(provider.id, "claude");
      finishNew(next);
      await waitFor(() => expect(container).toHaveTextContent(text));
      await act(async () => {
        finish(old);
        await pending;
      });
      expect(client.getQueryData(key)).toEqual(next);
      expect(read).toHaveBeenCalledTimes(2);
      expect(container).toHaveTextContent(text);
      expect(container).not.toHaveTextContent("剩余 58%");
    },
  );

  it("does not replace saved AccessKey usage when a draft login has no plan", async () => {
    const read = vi.spyOn(usageApi, "query");
    vi.spyOn(subscriptionApi, "qwenPlanLogin").mockResolvedValue();
    vi.spyOn(subscriptionApi, "qwenPlanUsage").mockRejectedValue("qwenNoPlan");
    vi.spyOn(subscriptionApi, "qwenPlanDisconnect").mockResolvedValue();
    const { client, unmount } = dialog({
      ...script,
      accessKeyId: "mock-id",
      secretAccessKey: "mock-secret",
    });
    const key = usageKeys.script(provider.id, "claude");
    const saved = { success: true, data: [usage()] };
    client.setQueryData(key, saved);
    await userEvent.click(screen.getByText(zh.usageScript.qwenUseBrowser));
    await userEvent.click(screen.getByText(zh.usageScript.qwenLogin));
    await screen.findByText(zh.usageScript.qwenNoPlan);
    unmount();
    expect(client.getQueryData(key)).toEqual(saved);
    expect(read).not.toHaveBeenCalled();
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

  it.each([
    "unchanged",
    "rotation",
    "restore",
    "new login",
    "during cancellation",
  ])(
    "applies a disconnect after closing only to its original account (%s)",
    async (change) => {
      let finish!: () => void;
      const disconnected = new Promise<void>((resolve) => {
        finish = resolve;
      });
      vi.spyOn(subscriptionApi, "qwenPlanDisconnect").mockReturnValue(
        disconnected,
      );
      const saved = { ...script, autoQueryInterval: 0 };
      const { client, container } = card(usage(42), "left", true, "all", saved);
      const key = usageKeys.script(provider.id, "claude");
      const modal = dialog(saved, true, client);
      await userEvent.click(
        await screen.findByText(zh.usageScript.qwenDisconnect),
      );
      modal.unmount();

      const next = { success: true, data: [usage(25)] };
      if (change === "new login") {
        vi.spyOn(subscriptionApi, "qwenPlanLogin").mockResolvedValue();
        vi.spyOn(usageApi, "query").mockResolvedValue(next);
        const replacement = dialog(saved, false, client);
        await userEvent.click(
          await screen.findByText(zh.usageScript.qwenLogin),
        );
        await waitFor(() => expect(client.getQueryData(key)).toEqual(next));
        replacement.unmount();
      } else if (change === "rotation" || change === "restore") {
        act(() => {
          if (change === "restore") acceptScriptGeneration(client, 1);
          else resetScriptUsage(client, provider.id, "claude");
          client.setQueryData(key, next);
        });
      }
      const cancel = vi.spyOn(client, "cancelQueries");
      await act(async () => {
        finish();
        await disconnected;
        if (change === "during cancellation") {
          expect(cancel).toHaveBeenCalledOnce();
          resetScriptUsage(client, provider.id, "claude");
          client.setQueryData(key, next);
        }
      });
      if (change === "unchanged") {
        expect(client.getQueryData(key)).toEqual({
          success: false,
          error: "qwenSignInRequired",
        });
        await waitFor(() =>
          expect(container).toHaveTextContent(zh.usageScript.qwenLogin),
        );
      } else {
        if (change !== "during cancellation")
          expect(cancel).not.toHaveBeenCalled();
        expect(client.getQueryData(key)).toEqual(next);
      }
    },
  );

  it("treats auto-detected Qwen with blank credentials as the saved browser login", async () => {
    vi.spyOn(subscriptionApi, "qwenPlanDisconnect").mockResolvedValue();
    const { client } = dialog(
      {
        ...script,
        codingPlanProvider: undefined,
        accessKeyId: "  ",
        secretAccessKey: "\t",
      },
      true,
    );
    const key = usageKeys.script(provider.id, "claude");
    client.setQueryData(key, { success: true, data: [usage()] });
    await userEvent.click(
      await screen.findByText(zh.usageScript.qwenDisconnect),
    );
    await waitFor(() =>
      expect(client.getQueryData(key)).toEqual({
        success: false,
        error: "qwenSignInRequired",
      }),
    );
  });

  it.each([
    [true, true],
    [false, true],
    [true, false],
    [false, false],
  ])(
    "drops an old browser read started with no query entry (saved=%s, restore=%s)",
    async (saved, restore) => {
      const old = { success: true, data: [usage(10)] };
      vi.spyOn(subscriptionApi, "qwenPlanDisconnect").mockResolvedValue();
      const login = vi
        .spyOn(subscriptionApi, "qwenPlanLogin")
        .mockResolvedValue();
      let finish!: (value: typeof old) => void;
      const request = new Promise<typeof old>((resolve) => {
        finish = resolve;
      });
      const preview = saved
        ? vi.spyOn(usageApi, "query").mockReturnValue(request)
        : vi.spyOn(subscriptionApi, "qwenPlanUsage").mockReturnValue(request);
      const { client } = dialog(
        saved
          ? legacy
          : { ...legacy, accessKeyId: "mock-id", secretAccessKey: "mock-sk" },
      );
      const key = usageKeys.script(provider.id, "claude");
      expect(client.getQueryState(key)).toBeUndefined();
      if (!saved)
        await userEvent.click(screen.getByText(zh.usageScript.qwenUseBrowser));
      await userEvent.click(await screen.findByText(zh.usageScript.qwenLogin));
      await waitFor(() => expect(preview).toHaveBeenCalledOnce());
      expect(login).toHaveBeenCalledWith(
        "claude",
        provider.id,
        expect.any(String),
      );
      expect(client.getQueryState(key)?.fetchStatus).toBe(
        saved ? "fetching" : undefined,
      );
      await act(async () => {
        if (restore) acceptScriptGeneration(client, 1);
        else resetScriptUsage(client, provider.id, "claude");
        finish(old);
      });
      expect(
        await screen.findByText(zh.usageScript.qwenLogin),
      ).toBeInTheDocument();
      expect(screen.queryByRole("meter")).toBeNull();
      expect(client.getQueryData(key)).toBeUndefined();
    },
  );

  it("does not publish an old browser preview after switching to AccessKey", async () => {
    const old = { success: true, data: [usage(10)] };
    const latest = { success: true, data: [usage(60)] };
    let finish!: (value: typeof old) => void;
    const preview = vi.spyOn(usageApi, "query").mockReturnValue(
      new Promise<typeof old>((resolve) => {
        finish = resolve;
      }),
    );
    const { client } = dialog(script, true);
    const key = usageKeys.script(provider.id, "claude");
    client.setQueryData(key, old);
    await screen.findByText(zh.usageScript.qwenConnected);
    await userEvent.click(screen.getByText(zh.subscription.refresh));
    await waitFor(() => expect(preview).toHaveBeenCalledOnce());
    await act(async () => {
      resetScriptUsage(client, provider.id, "claude");
      client.setQueryData(key, latest);
      finish(old);
    });
    await screen.findByText(zh.subscription.refresh);
    expect(client.getQueryData(key)).toEqual(latest);
  });

  it.each(["restore", "rotation", "newer result"])(
    "keeps a late manual preview out of the saved card after %s",
    async (change) => {
      const quota = {
        tool: "qwen_token_plan",
        credentialStatus: "valid" as const,
        credentialMessage: null,
        success: true,
        tiers: [{ name: "monthly", utilization: 17, resetsAt: null }],
        extraUsage: null,
        error: null,
        queriedAt: null,
      };
      let finish!: (value: typeof quota) => void;
      const preview = vi
        .spyOn(subscriptionApi, "getCodingPlanQuota")
        .mockReturnValue(
          new Promise<typeof quota>((resolve) => {
            finish = resolve;
          }),
        );
      const { client } = dialog({
        ...legacy,
        accessKeyId: "mock-id",
        secretAccessKey: "mock-secret",
      });
      const success = vi.spyOn(toast, "success");
      await userEvent.click(screen.getByText(zh.usageScript.testScript));
      await waitFor(() => expect(preview).toHaveBeenCalledOnce());
      expect(preview.mock.calls[0][4]).toBe("qwen_token_plan");
      const key = usageKeys.script(provider.id, "claude");
      const saved = { success: true, data: [usage(42)] };
      if (change === "restore") acceptScriptGeneration(client, 1);
      if (change === "rotation")
        resetScriptUsage(client, provider.id, "claude");
      if (change !== "rotation") client.setQueryData(key, saved);
      finish(quota);
      await screen.findByText(zh.usageScript.testScript);
      expect(client.getQueryData(key)).toEqual(
        change === "rotation" ? undefined : saved,
      );
      expect(success).not.toHaveBeenCalled();
    },
  );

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
