import { QueryClientProvider, type QueryClient } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import type { TFunction } from "i18next";
import { delay, http, HttpResponse } from "msw";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import {
  accountQuotaRegistration,
  cardAccountKey,
  isAccountQuotaQueryKey,
  isRefreshableAccountQuota,
  QUOTA_REGISTRY,
  quotaCardPlanQuery,
  quotaRegistration,
  runCardQuotaTest,
  useAccountQuotaPlans,
} from "@/components/quota/quotaRegistry";
import { AccountQuota } from "@/components/settings/auth/AccountQuota";
import type {
  QuotaAccountService,
  QuotaDisplay,
  QuotaPresentation,
  QuotaSourceKey,
} from "@/lib/api/subscription";
import { invalidateManagedAuthQuotaCaches } from "@/lib/query/subscription";
import type { AppId } from "@/lib/api/types";
import type { ManagedAuthProvider } from "@/lib/api/auth";
import backend from "../config/backendConstants.json";
import { server } from "../msw/server";
import { quotaSource } from "../utils/quotaSource";
import { createTestQueryClient } from "../utils/testQueryClient";
import {
  quotaPresentation,
  quotaViewScenario,
  sourceViewHandler,
  tierViewLine,
  type SourceViewCall,
} from "../utils/quotaView";

const TAURI = "http://tauri.local";

/** 订阅额度：一档 5 小时，带套餐名 */
const subscriptionView = () =>
  quotaPresentation([tierViewLine("five_hour", 10)], { planName: "Pro" });

/** 每个来源都有结果可回（后端替各种形状算好的模型）：这里只看登记表把查询、排版、缓存键接对了没有 */
const viewOf = ({ key }: SourceViewCall): QuotaPresentation => {
  if (key.kind === "clientLogin") return subscriptionView();
  switch (key.service) {
    case "copilot":
      return quotaViewScenario("copilotPro");
    case "codebuddy":
      return quotaViewScenario("codebuddyPaid");
    case "workbuddy":
      return quotaViewScenario("workbuddyFresh");
    default:
      return subscriptionView();
  }
};

let viewCalls: SourceViewCall[] = [];

beforeEach(() => {
  const views = sourceViewHandler(viewOf);
  viewCalls = views.calls;
  server.use(
    views.handler,
    http.post(`${TAURI}/kimi_oauth_status`, () =>
      HttpResponse.json({
        accounts: [],
        currentAccountId: null,
        primaryHidden: false,
      }),
    ),
  );
});

const withClient = (client: QueryClient, ui: React.ReactElement) =>
  render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);

const provider = { id: "card", name: "Card", settingsConfig: {} };

/** 没绑账号、跟授权中心默认账号的卡：后端解析出的来源键里是那个默认账号 */
const DEFAULT_ACCOUNT = "default-acc";
const defaultAccountKey = (display: QuotaDisplay): QuotaSourceKey | null => {
  const service = (
    { copilot: "copilot", codexAccount: "codex", xaiAccount: "xai" } as const
  )[display.kind as "copilot" | "codexAccount" | "xaiAccount"];
  return service && "accountId" in display && display.accountId === null
    ? { kind: "account", service, accountId: DEFAULT_ACCOUNT }
    : null;
};

/** 夹具卡的来源：没绑账号的带上后端解析出的默认账号 */
const sourceOf = (display: QuotaDisplay, autoQueryMinutes = 0) =>
  quotaSource(display, autoQueryMinutes, defaultAccountKey(display));

function renderCard(
  client: QueryClient,
  appId: AppId,
  display: QuotaDisplay,
  options: {
    isCurrent?: boolean;
    autoQueryMinutes?: number;
    /** 定不出账号：来源没有键 */
    unresolved?: boolean;
  } = {},
) {
  return withClient(
    client,
    <ProviderQuotaFooter
      appId={appId}
      provider={provider}
      source={
        options.unresolved
          ? quotaSource(display, options.autoQueryMinutes)
          : sourceOf(display, options.autoQueryMinutes)
      }
      isCurrent={options.isCurrent ?? true}
    />,
  );
}

describe("quota registry", () => {
  // 种类和账号服务的清单取自后端生成的夹具（frontend_parity_tests.rs）：后端加了一种、
  // 前端没登记，这里就会失败
  it("has an entry for every display kind the backend sends", () => {
    expect(Object.keys(QUOTA_REGISTRY).sort()).toEqual(
      [...backend.quotaEnums.displayKinds].sort(),
    );
    for (const kind of backend.quotaEnums.displayKinds) {
      expect(quotaRegistration(kind), kind).toBeDefined();
    }
  });

  it("has an account entry for every account service the backend sends", () => {
    for (const service of backend.quotaEnums.accountServices) {
      expect(accountQuotaRegistration(service)?.account, service).toBeDefined();
    }
  });

  it("shows nothing for a display kind it does not know, and warns once", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const unknown = { kind: "futureKind" } as unknown as QuotaDisplay;
      expect(quotaRegistration("futureKind")).toBeUndefined();
      // 原型上的名字不是登记的种类
      expect(quotaRegistration("toString")).toBeUndefined();
      expect(quotaCardPlanQuery("claude", quotaSource(unknown))).toBeNull();

      const client = createTestQueryClient();
      const { container, rerender } = withClient(
        client,
        <div data-testid="card">
          <span>card body</span>
          <ProviderQuotaFooter
            appId="claude"
            provider={provider}
            source={quotaSource(unknown)}
          />
        </div>,
      );
      rerender(
        <QueryClientProvider client={client}>
          <div data-testid="card">
            <span>card body</span>
            <ProviderQuotaFooter
              appId="claude"
              provider={provider}
              source={quotaSource(unknown)}
            />
          </div>
        </QueryClientProvider>,
      );
      // 卡片其余部分照常，额度区什么都不画
      expect(screen.getByText("card body")).toBeInTheDocument();
      expect(
        container.querySelector('[data-testid="card"]')?.children,
      ).toHaveLength(1);
      const aboutKind = warn.mock.calls.filter((call) =>
        String(call[0]).includes('"futureKind"'),
      );
      expect(aboutKind).toHaveLength(1);
    } finally {
      warn.mockRestore();
    }
  });

  it("shows nothing for an account service it does not know, and warns once", () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      const unknown = "futureService" as QuotaAccountService;
      expect(accountQuotaRegistration(unknown)).toBeUndefined();
      function Row() {
        const plans = useAccountQuotaPlans(unknown, ["acc"]);
        return (
          <div data-testid="row">
            <span>row body {Object.keys(plans).length}</span>
            <AccountQuota service={unknown} accountId="acc" login="me" />
          </div>
        );
      }
      const { container } = withClient(createTestQueryClient(), <Row />);
      expect(screen.getByText("row body 0")).toBeInTheDocument();
      expect(
        container.querySelector('[data-testid="row"]')?.children,
      ).toHaveLength(1);
      const aboutService = warn.mock.calls.filter((call) =>
        String(call[0]).includes('"futureService"'),
      );
      expect(aboutService).toHaveLength(1);
    } finally {
      warn.mockRestore();
    }
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "codexAccount", accountId: "acc" }, "claude"],
    [{ kind: "xaiAccount", accountId: null }, "codex"],
    [{ kind: "claudeAccount", accountId: "acc" }, "claude"],
    [{ kind: "agyAccount", accountId: "acc" }, "agy"],
    [{ kind: "kimi", accountId: "acc" }, "kimi"],
    [{ kind: "clientLogin" }, "grokbuild"],
    [{ kind: "copilot", accountId: "acc" }, "claude"],
  ])("draws %j on a card through the shared footer", async (display, appId) => {
    renderCard(createTestQueryClient(), appId, display);
    // 一档写成一行「剩余 x%」，整列能点着刷新
    expect(await screen.findByText("quota.tierLeft")).toBeInTheDocument();
    expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
  });

  // Copilot 的失败和别的账号额度同一套：确定性的失败以带类别的结果返回，每一种 Copilot
  // 展示面（反代卡绑了号 / 跟默认账号、Copilot CLI 官方卡、授权中心账号行、弹窗「测试」）
  // 都按类别写同一套文案
  const copilotFails = (
    scenario: "copilotLoginExpired" | "copilotFailed" | "copilotNoCredentials",
  ) => {
    server.use(sourceViewHandler(() => quotaViewScenario(scenario)).handler);
  };
  const COPILOT_CARDS: [QuotaDisplay, AppId][] = [
    [{ kind: "copilot", accountId: "acc" }, "claude"],
    [{ kind: "copilot", accountId: null }, "codex"],
    [{ kind: "copilotCli", accountId: "acc", cliLogin: null }, "copilot"],
  ];

  it.each(COPILOT_CARDS)(
    "writes an expired GitHub login on the %j card",
    async (display, appId) => {
      copilotFails("copilotLoginExpired");
      renderCard(createTestQueryClient(), appId, display);
      expect(await screen.findByText("quota.failed")).toBeInTheDocument();
      expect(screen.getByText("quota.reason.loginExpired")).toBeInTheDocument();
      // 留着刷新入口；后端的报错原文不上卡片
      expect(screen.getByTestId("quota-refresh-icon")).toBeInTheDocument();
      expect(screen.queryByText("401")).toBeNull();
    },
  );

  it.each(COPILOT_CARDS)(
    "writes any other Copilot failure with the backend's reason on the %j card",
    async (display, appId) => {
      copilotFails("copilotFailed");
      renderCard(createTestQueryClient(), appId, display);
      expect(await screen.findByText("quota.failed")).toBeInTheDocument();
      expect(screen.getByText("HTTP 404")).toBeInTheDocument();
    },
  );

  // 账号查出来是「没有凭据」（号不在了）：和别的服务一样卡片上不显示
  it.each(COPILOT_CARDS)(
    "shows nothing on the %j card when the account has no credentials",
    async (display, appId) => {
      copilotFails("copilotNoCredentials");
      const client = createTestQueryClient();
      const { container } = renderCard(client, appId, display);
      const key = [
        "copilot",
        "quota",
        ("accountId" in display && display.accountId) || DEFAULT_ACCOUNT,
      ];
      await waitFor(() => expect(client.getQueryData(key)).toBeDefined());
      expect(client.getQueryData(key)).toMatchObject({
        status: "hidden",
        failure: { kind: "noCredentials" },
      });
      expect(container).toBeEmptyDOMElement();
    },
  );

  // 定不出账号（卡上没绑、授权中心里也没有这个服务的账号）：来源没有键，不查、不显示，
  // 开着「只手动查询额度」时也不写「点刷新查询额度」
  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilot", accountId: null }, "claude"],
    [{ kind: "codexAccount", accountId: null }, "claude"],
    [{ kind: "xaiAccount", accountId: null }, "codex"],
    [{ kind: "workbuddy", accountId: null }, "workbuddy"],
    [{ kind: "codebuddy", accountId: null }, "codebuddy"],
  ])(
    "neither queries nor draws %j when no account can be determined",
    async (display, appId) => {
      for (const officialQuotaManualOnly of [false, true]) {
        server.use(
          http.post(`${TAURI}/get_settings`, () =>
            HttpResponse.json({ officialQuotaManualOnly }),
          ),
        );
        const client = createTestQueryClient();
        const { container, unmount } = renderCard(client, appId, display, {
          unresolved: true,
        });
        await delay(30);
        expect(container).toBeEmptyDOMElement();
        unmount();
      }
      expect(viewCalls).toEqual([]);
    },
  );

  // 卡上绑的是空白（`githubAccountId: "  "`）：后端解析不出账号，来源没有键——展示信息里
  // 那串空白不算账号，不查、不显示
  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilot", accountId: "  " }, "claude"],
    [{ kind: "codexAccount", accountId: "" }, "claude"],
  ])("treats a blank binding %j as no account", async (display, appId) => {
    for (const officialQuotaManualOnly of [false, true]) {
      server.use(
        http.post(`${TAURI}/get_settings`, () =>
          HttpResponse.json({ officialQuotaManualOnly }),
        ),
      );
      const { container, unmount } = renderCard(
        createTestQueryClient(),
        appId,
        display,
        { unresolved: true },
      );
      await delay(30);
      expect(container).toBeEmptyDOMElement();
      unmount();
    }
    expect(viewCalls).toEqual([]);
  });

  // 查哪个号以后端解析出的来源键为准：展示信息里的账号和它不一致（多了空白、还是旧的）
  // 时按来源键
  it("queries the account the backend resolved, not the one in the display info", () => {
    const key = (accountId: string) =>
      ({ kind: "account", service: "copilot", accountId }) as const;
    expect(cardAccountKey("copilot", " gh-1 ", key("gh-1"))).toEqual(
      key("gh-1"),
    );
    expect(cardAccountKey("copilot", "stale", key("gh-2"))).toEqual(
      key("gh-2"),
    );
    expect(cardAccountKey("copilot", null, key("gh-default"))).toEqual(
      key("gh-default"),
    );
    // 来源键不是这个服务的账号键：看展示信息里的账号，空白不算
    expect(
      cardAccountKey("copilot", " gh-1 ", { kind: "clientLogin", app: "agy" }),
    ).toEqual(key("gh-1"));
    expect(cardAccountKey("copilot", "  ", null)).toBeNull();
    expect(cardAccountKey("copilot", null, null)).toBeNull();
  });

  it("writes a Copilot failure on the Auth Center account row", async () => {
    copilotFails("copilotLoginExpired");
    withClient(
      createTestQueryClient(),
      <AccountQuota service="copilot" accountId="acc" login="me" />,
    );
    expect(await screen.findByText("额度查询失败")).toBeInTheDocument();
    expect(screen.getByText("quota.reason.loginExpired")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "刷新 me 的额度" }),
    ).toBeInTheDocument();
  });

  it.each(COPILOT_CARDS)(
    "reports a Copilot failure from the usage modal's test on the %j card",
    async (display, appId) => {
      const t = ((key: string) => key) as unknown as TFunction;
      const test = (unresolved = false) =>
        runCardQuotaTest(createTestQueryClient(), t, {
          appId,
          provider,
          source: unresolved ? quotaSource(display) : sourceOf(display),
        });
      copilotFails("copilotLoginExpired");
      expect(await test()).toEqual({
        ok: false,
        reason: "quota.reason.loginExpired",
      });
      copilotFails("copilotNoCredentials");
      expect(await test()).toEqual({
        ok: false,
        reason: "copilot.loginRequired",
      });
      copilotFails("copilotFailed");
      expect(await test()).toEqual({ ok: false, reason: "HTTP 404" });
      // 定不出查哪个 GitHub 账号：不查，说明要先登录
      if ("accountId" in display && display.accountId === null) {
        const before = viewCalls.length;
        expect(await test(true)).toEqual({
          ok: false,
          reason: "copilot.loginRequired",
        });
        expect(viewCalls).toHaveLength(before);
      }
    },
  );

  it("draws CodeBuddy credits as plan name and remaining on one line", async () => {
    const client = createTestQueryClient();
    client.setQueryData(["managed-auth-status", "codebuddy_oauth"], {
      provider: "codebuddy_oauth",
      authenticated: true,
      default_account_id: "acc",
      accounts: [{ id: "acc", login: "alice", requires_reauth: false }],
    });
    renderCard(client, "codebuddy", { kind: "codebuddy", accountId: "acc" });
    expect(await screen.findByText("专业版 150")).toBeInTheDocument();
    // 套餐名按界面语言查
    expect(viewCalls.at(-1)).toMatchObject({
      key: { kind: "account", service: "codebuddy", accountId: "acc" },
      lang: "zh",
    });
  });

  it("shows nothing for a client-login card that is not the current one", async () => {
    const client = createTestQueryClient();
    client.setQueryData(["subscription", "quota", "codex"], subscriptionView());
    const { container } = renderCard(
      client,
      "codex",
      { kind: "clientLogin" },
      { isCurrent: false },
    );
    await delay(20);
    expect(container).toBeEmptyDOMElement();
  });

  it.each<[QuotaDisplay, AppId]>([
    [{ kind: "copilot", accountId: "acc" }, "claude"],
    [{ kind: "copilot", accountId: null }, "claude"],
    [{ kind: "codexAccount", accountId: null }, "claude"],
    [{ kind: "xaiAccount", accountId: "acc" }, "codex"],
    [{ kind: "kimi", accountId: "acc" }, "kimi"],
    [{ kind: "agyAccount", accountId: "acc" }, "agy"],
    [{ kind: "clientLogin" }, "grokbuild"],
  ])(
    "reads the card plan for %j from the cache entry its query fills",
    async (display, appId) => {
      const client = createTestQueryClient();
      const plan = quotaCardPlanQuery(appId, sourceOf(display));
      expect(plan).not.toBeNull();
      renderCard(client, appId, display);
      await waitFor(() =>
        expect(client.getQueryData(plan!.queryKey)).toBeDefined(),
      );
    },
  );

  it.each(backend.quotaEnums.accountServices as QuotaAccountService[])(
    "queries a %s account row under the key the registry declares",
    async (service) => {
      const client = createTestQueryClient();
      const { keyPrefix, keySuffix } =
        accountQuotaRegistration(service)!.account;
      const key = [...keyPrefix, "acc", ...(keySuffix?.("zh") ?? [])];
      withClient(
        client,
        <AccountQuota service={service} accountId="acc" login="me" />,
      );
      await waitFor(() => expect(client.getQueryData(key)).toBeDefined());
      // 查到之后画成额度条，旁边有这个号自己的刷新按钮
      expect(await screen.findAllByRole("meter")).not.toHaveLength(0);
      expect(
        screen.getByRole("button", { name: "刷新 me 的额度" }),
      ).toBeInTheDocument();
      expect(isAccountQuotaQueryKey(key)).toBe(true);
      expect(isRefreshableAccountQuota(key, client)).toBe(true);
    },
  );

  it("says the account quota is loading until the first result arrives", async () => {
    let release: () => void = () => {};
    const released = new Promise<void>((resolve) => {
      release = resolve;
    });
    server.use(
      sourceViewHandler(async () => {
        await released;
        return subscriptionView();
      }).handler,
    );
    withClient(
      createTestQueryClient(),
      <AccountQuota service="codex" accountId="acc" login="me" />,
    );
    expect(await screen.findByText("正在查询额度…")).toBeInTheDocument();
    release();
    expect(await screen.findAllByRole("meter")).toHaveLength(1);
    expect(screen.queryByText("正在查询额度…")).not.toBeInTheDocument();
  });

  /**
   * 这条查询多久之后再问一次（毫秒；false：不定时来问）。什么时候问由 `quotaSchedule` 按
   * 后端随模型下发的间隔排，这里的样本模型没带间隔，用的是后端随来源下发的那张卡的间隔。
   */
  const pollInterval = (client: QueryClient, key: readonly unknown[]) => {
    const query = client.getQueryCache().find({ queryKey: key });
    const interval = (
      query?.observers[0]?.options as { refetchInterval?: unknown } | undefined
    )?.refetchInterval;
    return typeof interval === "function" ? interval(query) : interval;
  };

  // 定时重查的间隔只有一个来源：后端随额度来源下发的 autoQueryMinutes。各种卡的查询都照它
  // 轮询，登记表和 hook 里没有自己的默认值
  it.each<[QuotaDisplay, AppId, unknown[]]>([
    [
      { kind: "copilot", accountId: "acc" },
      "claude",
      ["copilot", "quota", "acc"],
    ],
    [
      { kind: "copilotCli", accountId: "acc", cliLogin: null },
      "copilot",
      ["copilot", "quota", "acc"],
    ],
    [
      { kind: "codexAccount", accountId: "acc" },
      "claude",
      ["codex_oauth", "quota", "acc"],
    ],
    [
      { kind: "xaiAccount", accountId: null },
      "codex",
      ["xai_oauth", "quota", DEFAULT_ACCOUNT],
    ],
    [
      { kind: "claudeAccount", accountId: "acc" },
      "claude",
      ["claude_official", "quota", "acc"],
    ],
    [
      { kind: "agyAccount", accountId: "acc" },
      "agy",
      ["agy_oauth", "quota", "acc"],
    ],
    [
      { kind: "kimi", accountId: "acc" },
      "kimi",
      ["kimi_oauth", "quota", "acc"],
    ],
    [
      { kind: "clientLogin" },
      "grokbuild",
      ["subscription", "quota", "grokbuild"],
    ],
    [
      { kind: "workbuddy", accountId: "acc" },
      "workbuddy",
      ["workbuddy-account-quota", "acc"],
    ],
  ])(
    "polls the current %j card at the interval the backend resolved",
    async (display, appId, key) => {
      const resolved = createTestQueryClient();
      renderCard(resolved, appId, display, { autoQueryMinutes: 7 });
      await waitFor(() => expect(pollInterval(resolved, key)).toBe(7 * 60_000));

      // 间隔为 0：只查一次，不轮询
      const off = createTestQueryClient();
      renderCard(off, appId, display, { autoQueryMinutes: 0 });
      await waitFor(() => expect(off.getQueryData(key)).toBeDefined());
      expect(pollInterval(off, key)).toBe(false);
    },
  );

  it("does not poll a card that is not the current one", async () => {
    const key = ["claude_official", "quota", "acc"];
    const idle = createTestQueryClient();
    renderCard(
      idle,
      "claude",
      { kind: "claudeAccount", accountId: "acc" },
      { isCurrent: false, autoQueryMinutes: 12 },
    );
    await waitFor(() => expect(idle.getQueryData(key)).toBeDefined());
    expect(pollInterval(idle, key)).toBe(false);
  });

  // 授权中心的账号行不轮询：打开页面时查一次
  it.each(backend.quotaEnums.accountServices as QuotaAccountService[])(
    "does not poll a %s account row",
    async (service) => {
      const client = createTestQueryClient();
      const { keyPrefix, keySuffix } =
        accountQuotaRegistration(service)!.account;
      const key = [...keyPrefix, "acc", ...(keySuffix?.("zh") ?? [])];
      withClient(
        client,
        <AccountQuota service={service} accountId="acc" login="me" />,
      );
      await waitFor(() => expect(client.getQueryData(key)).toBeDefined());
      expect(pollInterval(client, key) || false).toBe(false);
    },
  );

  it("only treats registered account quota queries as refreshable", () => {
    const client = createTestQueryClient();
    for (const key of [
      ["agy_oauth", "last_quota", "acc"],
      ["claude_official", "default_plan"],
      ["subscription", "quota", "claude"],
      ["providers", "claude"],
    ]) {
      expect(isAccountQuotaQueryKey(key), key.join("/")).toBe(false);
      expect(isRefreshableAccountQuota(key, client)).toBe(false);
    }
    // 还没定下账号的查询（卡上绑的号不在了）不拿去重查
    expect(
      isRefreshableAccountQuota(
        ["codebuddy_oauth", "quota", null, "zh"],
        client,
      ),
    ).toBe(false);
    expect(
      isRefreshableAccountQuota(["workbuddy-account-quota", null], client),
    ).toBe(false);
  });

  // 授权中心移除账号、登出、换默认账号后清的额度缓存（`invalidateManagedAuthQuotaCaches`）
  // 里写着各服务的键前缀，和登记表里的 `keyPrefix` 是两份。这张表把两边对上：每个账号服务
  // 都要在这里表态（后端加了账号服务而这里没写，typecheck 和下面第一条都过不了），写了
  // 授权中心服务名的，它登记的键必须真的被那个函数清掉。
  const AUTH_PROVIDER_OF = {
    codex: "codex_oauth",
    claude: "claude_official",
    xai: "xai_oauth",
    agy: "agy_oauth",
    copilot: "github_copilot",
    codebuddy: "codebuddy_oauth",
    // 那个函数不管这两家（和上游一致）：Kimi 的账号有自己的删除命令，不经授权中心的
    // 通用移除 / 登出；`workbuddy_account` 不在它的分支里
    kimi: null,
    workbuddy: null,
  } as const satisfies Record<QuotaAccountService, ManagedAuthProvider | null>;

  it("says for every account service whether auth-center changes clear its quota cache", () => {
    expect(Object.keys(AUTH_PROVIDER_OF).sort()).toEqual(
      [...backend.quotaEnums.accountServices].sort(),
    );
  });

  it.each(
    (
      Object.entries(AUTH_PROVIDER_OF) as [
        QuotaAccountService,
        ManagedAuthProvider | null,
      ][]
    ).filter(
      (entry): entry is [QuotaAccountService, ManagedAuthProvider] =>
        entry[1] !== null,
    ),
  )(
    "clears %s account quota caches under the registered key",
    async (service, authProvider) => {
      const account = accountQuotaRegistration(service)!.account;
      const keyOf = (accountId: string) => [
        ...account.keyPrefix,
        accountId,
        ...(account.keySuffix?.("zh") ?? []),
      ];
      for (const options of [{ accountId: "acc" }, { allAccounts: true }]) {
        const client = createTestQueryClient();
        client.setQueryData(keyOf("acc"), subscriptionView());
        await invalidateManagedAuthQuotaCaches(client, authProvider, options);
        expect(
          client.getQueryData(keyOf("acc")),
          JSON.stringify(options),
        ).toBeUndefined();
        client.clear();
      }
      // 只清指定的号，别的号留着
      const client = createTestQueryClient();
      client.setQueryData(keyOf("acc"), subscriptionView());
      client.setQueryData(keyOf("other"), subscriptionView());
      await invalidateManagedAuthQuotaCaches(client, authProvider, {
        accountId: "acc",
      });
      expect(client.getQueryData(keyOf("other"))).toBeDefined();
      client.clear();
    },
  );
});
