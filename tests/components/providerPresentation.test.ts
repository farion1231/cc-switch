import { describe, expect, it, vi } from "vitest";
import { OFFICIAL_AUTH_TARGET_BY_APP } from "@/lib/authBinding";
import { providerPresets as claudeProviderPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { geminiProviderPresets } from "@/config/geminiProviderPresets";
import { grokBuildProviderPresets } from "@/config/grokBuildProviderPresets";
import { kimiProviderPresets } from "@/config/kimiProviderPresets";
import { dshProviderPresets } from "@/config/dshProviderPresets";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { mcodeProviderPresets } from "@/config/mcodeProviderPresets";
import { zcodeProviderPresets } from "@/config/zcodeProviderPresets";
import { stepcodeProviderPresets } from "@/config/stepcodeProviderPresets";
import { extractCodexBaseUrl } from "@/utils/codexConfigUtils";
import {
  buildGrokBuildConfig,
  parseGrokBuildConfig,
} from "@/utils/grokBuildConfig";
import claudeFields from "../config/claudeKeyFields.json";
import type { TFunction } from "i18next";
import type { Provider } from "@/types";
import type { AppMode } from "@/types/proxy";
import { getOpencodeDeclaredModels } from "@/components/providers/forms/helpers/opencodeFormUtils";
import {
  buildAdditiveSections,
  buildSwitchSections,
  queueMoveSortUpdates,
  type ProviderSection,
  type SwitchModeInput,
} from "@/components/providers/presentation";

const t = ((key: string, options?: Record<string, unknown>) =>
  options && "count" in options
    ? `${key}:${String(options.count)}`
    : key) as unknown as TFunction;

const provider = (id: string, overrides: Partial<Provider> = {}): Provider => ({
  id,
  name: id,
  settingsConfig: {},
  ...overrides,
});

const official = provider("official", { category: "official" });
const relay = provider("relay");
const backup = provider("backup");
/** Claude 下走 OpenAI 格式：需要路由 */
const converted = provider("converted", { meta: { apiFormat: "openai_chat" } });

function actions() {
  return {
    switchDirect: vi.fn(),
    needsRouteDialog: vi.fn(),
    exitAndUse: vi.fn(),
    routeTo: vi.fn(),
    queueAdd: vi.fn(),
    queueRemove: vi.fn(),
    queueMove: vi.fn(),
    stackAdd: vi.fn(),
    stackRemove: vi.fn(),
    stackSetDefault: vi.fn(),
  };
}

function build(
  overrides: Partial<SwitchModeInput> & { active: AppMode; view: AppMode },
) {
  const input: SwitchModeInput = {
    app: "claude",
    t,
    providers: [official, relay, backup, converted],
    directId: "relay",
    routeId: null,
    failoverOn: false,
    queue: [],
    stackMembers: new Map(),
    routingReason: () => "reason",
    serviceRunning: true,
    actions: actions(),
    ...overrides,
  };
  return { sections: buildSwitchSections(input), input };
}

const item = (sections: ProviderSection[], id: string) => {
  for (const section of sections) {
    const found = section.items.find((entry) => entry.provider.id === id);
    if (found) return { section: section.key, ...found.presentation };
  }
  throw new Error(`no card for ${id}`);
};

const button = (sections: ProviderSection[], id: string, key: string) => {
  const found = item(sections, id).buttons.find((b) => b.key === key);
  if (!found) throw new Error(`no ${key} button on ${id}`);
  return found;
};

/** 「更多」菜单里的「设为默认」 */
const setDefaultItem = (sections: ProviderSection[], id: string) => {
  const found = item(sections, id).menuItems?.find(
    (m) => m.key === "setDefault",
  );
  if (!found) throw new Error(`no setDefault menu item on ${id}`);
  return found;
};

describe("buildSwitchSections — direct", () => {
  it.each([
    ...claudeFields.protocolSelectors,
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_CUSTOM_HEADERS",
  ])("does not assume a local Claude login with %s", (key) => {
    const card = {
      ...official,
      settingsConfig: { env: { [key]: "1" } },
    };
    const { sections } = build({
      active: "direct",
      view: "direct",
      providers: [card],
    });
    expect(item(sections, card.id).chips[0].label).toBe(
      key === "ANTHROPIC_API_KEY"
        ? "providerCard.chip.official · API Key"
        : "providerCard.chip.official",
    );
  });

  const anthropic = claudeProviderPresets.find(
    (p) => p.name === "Anthropic API",
  )!.settingsConfig;
  const google = geminiProviderPresets.find(
    (p) => p.name === "Gemini API",
  )!.settingsConfig;
  const openai = codexProviderPresets.find((p) => p.name === "OpenAI API")!;
  const xai = grokBuildProviderPresets.find((p) => p.name === "xAI (Grok)")!;
  const grok = buildGrokBuildConfig({
    ...parseGrokBuildConfig(""),
    apiKey: "fixture",
    baseUrl: extractCodexBaseUrl(xai.config)!,
  });
  it.each([
    ["claude", anthropic],
    ["claude-desktop", anthropic],
    ["gemini", google],
    ["agy", google],
    ["agy", { env: {} }],
    ["codex", { auth: openai.auth, config: openai.config }],
    ["grokbuild", { config: grok }],
  ] as const)("labels %s first-party API presets", (app, preset) => {
    const settingsConfig: Provider["settingsConfig"] = structuredClone(preset);
    if (settingsConfig.env)
      settingsConfig.env[
        app === "gemini" || app === "agy"
          ? "GEMINI_API_KEY"
          : "ANTHROPIC_API_KEY"
      ] = "fixture";
    if (app === "codex") settingsConfig.auth.OPENAI_API_KEY = "fixture";
    const { sections } = build({
      app,
      active: "direct",
      view: "direct",
      providers: [provider("key", { settingsConfig })],
    });
    expect(item(sections, "key").chips[0].label).toBe(
      "providerCard.chip.official · API Key",
    );
  });

  it("labels Codex official sources without guessing for incomplete or third-party cards", () => {
    const { sections } = build({
      app: "codex",
      active: "direct",
      view: "direct",
      providers: [
        provider("codex-official", { category: "official" }),
        provider("key", {
          category: "official",
          settingsConfig: { auth: { OPENAI_API_KEY: "test" } },
        }),
        official,
        relay,
      ],
    });
    expect(item(sections, "codex-official").chips[0].label).toBe(
      "providerCard.chip.official · providerCard.chip.nativeLogin",
    );
    expect(item(sections, "key").chips[0].label).toBe(
      "providerCard.chip.official · API Key",
    );
    expect(item(sections, "official").chips[0].label).toBe(
      "providerCard.chip.official",
    );
    expect(item(sections, "relay").chips).toEqual([]);
  });

  it.each([
    ...["keyring", "auto", "ephemeral", "unknown"].map(
      (store) => `cli_auth_credentials_store = "${store}"`,
    ),
    'openai_base_url = "https://relay.example/v1"',
    ...[
      'env_key = "OTHER_KEY"',
      "auth = {}",
      "aws = {}",
      'http_headers = { Authorization = "fixture" }',
      'env_http_headers = { authorization = "OTHER_KEY" }',
    ].map((field) =>
      openai.config.replace("requires_openai_auth = true", field),
    ),
  ])(
    "does not infer Codex credentials from overridden routes or credential stores (%#)",
    (config) => {
      const card = provider("codex-official", {
        category: "official",
        settingsConfig: { auth: { OPENAI_API_KEY: "fixture" }, config },
      });
      const { sections } = build({
        app: "codex",
        active: "direct",
        view: "direct",
        providers: [card],
      });
      expect(item(sections, card.id).chips[0].label).toBe(
        "providerCard.chip.official",
      );
    },
  );

  it.each([
    [
      { OPENAI_API_KEY: "test" },
      "providerCard.chip.official",
      'base_url = "https://api.openai.com.example/v1"',
    ],
    [{ OPENAI_API_KEY: "test" }, "providerCard.chip.official · API Key"],
    [
      { auth_mode: "apikey", OPENAI_API_KEY: "test" },
      "providerCard.chip.official · API Key",
      'cli_auth_credentials_store = "file"',
    ],
    [
      { auth_mode: "chatgpt", OPENAI_API_KEY: "old" },
      "providerCard.chip.official",
    ],
    [
      { bedrock_access_keys: {}, OPENAI_API_KEY: "old" },
      "providerCard.chip.official",
    ],
    [{ tokens: { access_token: "saved" } }, "providerCard.chip.official"],
    [
      { tokens: { refresh_token: "saved" }, OPENAI_API_KEY: "test" },
      "providerCard.chip.official",
    ],
  ])(
    "does not label a stored Codex credential as local login (%#)",
    (auth, label, config?: string) => {
      const card = provider("codex-official", {
        category: "official",
        settingsConfig: { auth, config },
      });
      const { sections } = build({
        app: "codex",
        active: "direct",
        view: "direct",
        providers: [card],
      });
      expect(item(sections, card.id).chips[0].label).toBe(label);
    },
  );

  it("marks the direct provider in use and asks before switching to one that needs routing", () => {
    const { sections, input } = build({ active: "direct", view: "direct" });

    expect(item(sections, "relay")).toMatchObject({
      tone: "direct",
      status: { label: "providerCard.status.inUse", dot: "direct" },
      buttons: [],
    });
    button(sections, "backup", "switch").onClick();
    expect(input.actions.switchDirect).toHaveBeenCalledWith(backup);

    button(sections, "converted", "switch").onClick();
    expect(input.actions.needsRouteDialog).toHaveBeenCalledWith(converted);
    expect(item(sections, "converted").chips.map((c) => c.key)).toContain(
      "needsRoute",
    );
  });

  it("offers back-to-direct while viewing direct from routing, except for providers that need routing", () => {
    const { sections, input } = build({
      active: "route",
      view: "direct",
      routeId: "backup",
    });

    expect(item(sections, "relay").chips.map((c) => c.key)).toContain("direct");
    button(sections, "backup", "exitAndUse").onClick();
    expect(input.actions.exitAndUse).toHaveBeenCalledWith(backup);
    expect(
      button(sections, "converted", "exitAndUse").disabledReason,
    ).toBeTruthy();
  });
});

describe("buildSwitchSections — delete guard", () => {
  // 后端 is_referenced：直连指针、路由 / 聚合模式下的当前路由都删不掉，哪个视图都要标出来
  it("disables delete on the direct provider in every view", () => {
    for (const view of ["direct", "route", "stack"] as AppMode[]) {
      const { sections } = build({ active: "direct", view });
      expect(item(sections, "relay").deleteDisabledReason).toBe(
        "providerCard.reason.inUseCannotDelete",
      );
      expect(item(sections, "backup").deleteDisabledReason).toBeUndefined();
    }
  });

  it("also disables delete on the provider being routed to while routing", () => {
    const { sections } = build({
      active: "route",
      view: "direct",
      routeId: "backup",
    });
    // 直连那家此时不算在用，原因要说清是「退出路由后会回到它」（#8277）
    expect(item(sections, "relay").deleteDisabledReason).toBe(
      "providerCard.reason.directDefaultCannotDelete",
    );
    expect(item(sections, "backup").deleteDisabledReason).toBe(
      "providerCard.reason.inUseCannotDelete",
    );
    expect(item(sections, "converted").deleteDisabledReason).toBeUndefined();

    // 直连时 routeId 只是上次的路由，不算在用
    const direct = build({
      active: "direct",
      view: "route",
      routeId: "backup",
    });
    expect(
      item(direct.sections, "backup").deleteDisabledReason,
    ).toBeUndefined();
  });
});

describe("buildSwitchSections — route", () => {
  it("routes to a provider and keeps official subscriptions out", () => {
    const { sections, input } = build({
      active: "route",
      view: "route",
      routeId: "backup",
    });

    expect(item(sections, "backup")).toMatchObject({
      tone: "route",
      status: { label: "providerCard.status.routing" },
    });
    button(sections, "relay", "routeHere").onClick();
    expect(input.actions.routeTo).toHaveBeenCalledWith(relay);
    // 路由页上没有跟直连那家有关的操作，不标「直连时使用」
    expect(item(sections, "relay").chips).toEqual([]);
    expect(item(sections, "official").dim).toBe(true);
    expect(button(sections, "official", "blocked").disabledReason).toBe(
      "providerCard.reason.noRoute",
    );
  });

  it("splits the failover queue from the rest and only moves within the queue", () => {
    const { sections, input } = build({
      active: "route",
      view: "route",
      routeId: "relay",
      failoverOn: true,
      queue: ["relay", "backup"],
    });

    expect(sections.map((s) => [s.key, s.items.length])).toEqual([
      ["queue", 2],
      ["rest", 2],
    ]);
    expect(item(sections, "relay")).toMatchObject({
      tone: "route",
      showHealth: true,
      chips: [{ key: "priority", label: "P1" }],
    });
    expect(item(sections, "relay").move?.onUp).toBeUndefined();
    item(sections, "relay").move?.onDown?.();
    expect(input.actions.queueMove).toHaveBeenCalledWith(relay, 1);
    expect(item(sections, "backup").move?.onDown).toBeUndefined();

    button(sections, "converted", "queueAdd").onClick();
    expect(input.actions.queueAdd).toHaveBeenCalledWith(converted);
    button(sections, "backup", "queueRemove").onClick();
    expect(input.actions.queueRemove).toHaveBeenCalledWith(backup);

    // 直连那家不在队列里时也不标「直连时使用」
    const outside = build({
      active: "route",
      view: "route",
      routeId: "backup",
      failoverOn: true,
      queue: ["backup"],
    });
    expect(item(outside.sections, "relay")).toMatchObject({
      section: "rest",
      chips: [],
    });
  });

  it("numbers the queue by its full order and marks the recorded route, not the first visible card", () => {
    // 搜索把 P1 过滤掉了：剩下的卡序号、上下移仍按完整队列算
    const { sections, input } = build({
      active: "route",
      view: "route",
      routeId: "backup",
      failoverOn: true,
      queue: ["relay", "backup", "converted"],
      providers: [backup, converted],
    });

    expect(item(sections, "backup").chips).toEqual([
      { key: "priority", label: "P2", tone: "outline" },
    ]);
    expect(item(sections, "converted").chips[0].label).toBe("P3");
    item(sections, "backup").move?.onUp?.();
    expect(input.actions.queueMove).toHaveBeenCalledWith(backup, -1);
    expect(item(sections, "converted").move?.onDown).toBeUndefined();

    // 转移成功后后端记下的路由是 backup：「路由中」在它身上，不在队首
    expect(item(sections, "backup")).toMatchObject({
      tone: "route",
      status: { label: "providerCard.status.routing" },
    });
    expect(item(sections, "converted").status).toBeUndefined();

    // 记下的路由已不在队列里：退回队首
    const fallback = build({
      active: "route",
      view: "route",
      routeId: "official",
      failoverOn: true,
      queue: ["relay", "backup"],
    });
    expect(item(fallback.sections, "relay").tone).toBe("route");
    expect(item(fallback.sections, "backup").tone).toBeUndefined();
  });

  it("keeps Codex official accounts out of the failover queue with a reason", () => {
    // 后端 require_failover_provider 会拒绝；卡上要先说清楚，而不是点了没反应
    const managed = provider("managed", {
      settingsConfig: { auth: {}, config: "" },
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "codex_oauth",
          accountId: "acct",
        },
      },
    } as Partial<Provider>);
    const { sections, input } = build({
      app: "codex",
      active: "route",
      view: "route",
      routeId: "relay",
      failoverOn: true,
      queue: ["relay"],
      providers: [relay, backup, managed],
    });

    expect(item(sections, "managed").dim).toBe(true);
    expect(button(sections, "managed", "blocked").disabledReason).toBe(
      "providerCard.reason.noFailover",
    );
    button(sections, "backup", "queueAdd").onClick();
    expect(input.actions.queueAdd).toHaveBeenCalledWith(backup);
  });

  it("keeps Antigravity's queue to the route's protocol", () => {
    // 后端 same_wire_protocol：agy 一个网关一种协议，代理不转格式
    const key = {
      GEMINI_API_KEY: "k",
      GOOGLE_GEMINI_BASE_URL: "https://relay.test",
    };
    const packy = provider("packy", { settingsConfig: { env: key } });
    const rc = provider("rc", { settingsConfig: { env: key } });
    const deepseek = provider("deepseek", {
      settingsConfig: { env: key, gateway: { wireProtocol: "openai" } },
    });
    const kimi = provider("kimi", {
      settingsConfig: { env: key, gateway: { wireProtocol: "openai" } },
    });
    const { sections } = build({
      app: "agy",
      active: "route",
      view: "route",
      routeId: "packy",
      failoverOn: true,
      // kimi 是路由换协议之前加进来的
      queue: ["packy", "kimi"],
      // 搜索把路由那家过滤掉了，也照样按它的协议判断
      providers: [rc, deepseek, kimi],
      routeProvider: packy,
    });

    expect(button(sections, "deepseek", "blocked").disabledReason).toBe(
      "providerCard.reason.noFailoverProtocol",
    );
    expect(button(sections, "rc", "queueAdd")).toBeDefined();
    expect(item(sections, "kimi").chips.map((chip) => chip.key)).toEqual([
      "priority",
      "otherProtocol",
    ]);
    expect(button(sections, "kimi", "queueRemove")).toBeDefined();
  });

  it("offers no row action while previewing route from direct", () => {
    const { sections } = build({
      active: "direct",
      view: "route",
      routeId: "backup",
    });

    // 进入路由只有通知条一个入口（目标在确认框里选、预选上次那家），行上没有主操作，
    // 也不标上次路由的那家和直连那家
    for (const id of ["relay", "backup", "converted"]) {
      expect(item(sections, id).buttons).toEqual([]);
      expect(item(sections, id).chips).toEqual([]);
      expect(item(sections, id).menuItems).toBeUndefined();
    }
    // 不能路由的官方订阅没有按钮可挂原因，原因在「官方」徽标上
    expect(item(sections, "official")).toMatchObject({
      dim: true,
      buttons: [],
      chips: [{ key: "official", title: "providerCard.reason.noRoute" }],
    });
  });
});

describe("buildSwitchSections — stack", () => {
  it("shows the default, members and available providers", () => {
    const { sections, input } = build({
      active: "stack",
      view: "stack",
      routeId: "relay",
      stackMembers: new Map([
        ["relay", 2],
        ["backup", 0],
      ]),
    });

    expect(sections.map((s) => [s.key, s.items.length])).toEqual([
      ["default", 1],
      ["members", 1],
      ["available", 2],
    ]);
    expect(item(sections, "relay")).toMatchObject({
      section: "default",
      tone: "stack",
      status: { label: "providerCard.status.currentDefault" },
    });
    // 发布了 0 个模型的成员要提醒
    expect(item(sections, "backup").chips[0]).toMatchObject({
      key: "models",
      tone: "warning",
    });
    // 行上只有名单的移除 / 添加；「设为默认」在「更多」菜单里
    expect(item(sections, "backup").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    button(sections, "backup", "remove").onClick();
    expect(input.actions.stackRemove).toHaveBeenCalledWith(backup);
    expect(setDefaultItem(sections, "backup")).toMatchObject({
      label: "providerCard.action.setDefault",
      disabledReason: undefined,
    });
    setDefaultItem(sections, "backup").onSelect();
    expect(input.actions.stackSetDefault).toHaveBeenCalledWith(backup);

    button(sections, "converted", "add").onClick();
    expect(input.actions.stackAdd).toHaveBeenCalledWith(converted);
    // 还没添加的也能直接设为默认
    setDefaultItem(sections, "converted").onSelect();
    expect(input.actions.stackSetDefault).toHaveBeenCalledWith(converted);
    // 默认那家自己没有这一项
    expect(item(sections, "relay").menuItems).toBeUndefined();
    // Claude 官方订阅不能进聚合，也做不了默认
    expect(button(sections, "official", "blocked").disabledReason).toBe(
      "providerCard.reason.noStack",
    );
    expect(item(sections, "official").menuItems).toBeUndefined();
  });

  it("previews the stack outside Stack mode: rows only edit the list", () => {
    const { sections, input } = build({
      active: "direct",
      view: "stack",
      routeId: null,
      stackMembers: new Map([["backup", 1]]),
    });

    // 没有路由目标时，默认那家落在直连那家
    expect(item(sections, "relay")).toMatchObject({
      section: "default",
      tone: undefined,
      status: { label: "providerCard.status.defaultAfterSwitch" },
    });
    // 行上没有会切模式的按钮，只有名单的添加 / 移除
    expect(item(sections, "backup").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    expect(item(sections, "converted").buttons.map((b) => b.key)).toEqual([
      "add",
    ]);
    button(sections, "converted", "add").onClick();
    expect(input.actions.stackAdd).toHaveBeenCalledWith(converted);
    button(sections, "backup", "remove").onClick();
    expect(input.actions.stackRemove).toHaveBeenCalledWith(backup);
    expect(input.actions.stackSetDefault).not.toHaveBeenCalled();
    // 「设为默认」在「更多」菜单里：直连时能点（只记下选择）
    expect(setDefaultItem(sections, "backup").disabledReason).toBeUndefined();
    setDefaultItem(sections, "converted").onSelect();
    expect(input.actions.stackSetDefault).toHaveBeenCalledWith(converted);
  });

  it("does not let the Stack default change from the preview while routing", () => {
    // 默认和路由目标是同一个指针：路由中改它就是当场换路由
    const { sections } = build({
      active: "route",
      view: "stack",
      routeId: "relay",
      stackMembers: new Map([["backup", 1]]),
    });

    expect(item(sections, "relay").section).toBe("default");
    for (const id of ["backup", "converted"]) {
      expect(setDefaultItem(sections, id).disabledReason).toBe(
        "providerCard.reason.defaultWhileRouting",
      );
    }
  });

  it("shows a Codex official account outside Stack mode with only the reason it cannot be added", () => {
    const account = provider("account", {
      category: "official",
      settingsConfig: { auth: {}, config: "" },
    });
    const { sections } = build({
      app: "codex",
      active: "direct",
      view: "stack",
      providers: [relay, account],
    });

    expect(item(sections, "account").section).toBe("available");
    expect(item(sections, "account").buttons.map((b) => b.key)).toEqual([
      "add",
    ]);
    expect(button(sections, "account", "add").disabledReason).toBe(
      "providerCard.reason.officialStack",
    );
    // 它能做默认
    expect(setDefaultItem(sections, "account").disabledReason).toBeUndefined();
  });

  it("never lets ChatGPT accounts be added in Codex Stack mode, even legacy cards without a category", () => {
    const managed = provider("managed", {
      settingsConfig: { auth: {}, config: "" },
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "codex_oauth",
          accountId: "acct",
        },
      },
    } as Partial<Provider>);
    const { sections, input } = build({
      app: "codex",
      active: "stack",
      view: "stack",
      providers: [relay, backup, managed],
      routeId: "relay",
      stackMembers: new Map([["relay", 1]]),
    });

    expect(item(sections, "managed").chips[0]).toMatchObject({
      key: "official",
      label: "providerCard.chip.official · nav.auth",
    });
    expect(button(sections, "managed", "add").disabledReason).toBe(
      "providerCard.reason.officialStack",
    );
    setDefaultItem(sections, "managed").onSelect();
    expect(input.actions.stackSetDefault).toHaveBeenCalledWith(managed);
  });
});

describe("buildSwitchSections — Antigravity stack", () => {
  it("only takes members that speak the default's protocol", () => {
    // 后端 stack::agy_unpublished_reason / check_stack_member：一个网关一种协议
    const key = {
      GEMINI_API_KEY: "k",
      GOOGLE_GEMINI_BASE_URL: "https://relay.test",
    };
    const packy = provider("packy", { settingsConfig: { env: key } });
    const rc = provider("rc", { settingsConfig: { env: key } });
    const deepseek = provider("deepseek", {
      settingsConfig: { env: key, gateway: { wireProtocol: "openai" } },
    });
    const kimi = provider("kimi", {
      settingsConfig: { env: key, gateway: { wireProtocol: "openai" } },
    });
    const keyless = provider("keyless", { settingsConfig: { env: {} } });
    const { sections } = build({
      app: "agy",
      active: "stack",
      view: "stack",
      routeId: "packy",
      // kimi 是默认那家换协议之前加进来的
      stackMembers: new Map([
        ["packy", 0],
        ["kimi", 0],
      ]),
      // 搜索把默认那家过滤掉了，也照样按它的协议判断
      providers: [rc, deepseek, kimi, keyless],
      routeProvider: packy,
    });

    expect(button(sections, "rc", "add")).toBeDefined();
    expect(button(sections, "deepseek", "blocked").disabledReason).toBe(
      "providerCard.reason.noStackProtocol",
    );
    expect(button(sections, "keyless", "blocked").disabledReason).toBe(
      "providerCard.reason.noRouteNoKey",
    );
    expect(item(sections, "kimi")).toMatchObject({ section: "members" });
    expect(item(sections, "kimi").chips[0]).toMatchObject({
      key: "otherProtocol",
      title: "providerCard.reason.stackProtocolUnpublished",
    });
    expect(button(sections, "kimi", "remove")).toBeDefined();
    expect(
      sections.find((section) => section.key === "default")?.help?.body,
    ).toBe("providerCard.section.stackDefaultHelpAgy");
  });
});

const additiveActions = () => ({
  add: vi.fn(),
  remove: vi.fn(),
  disableOmo: vi.fn(),
  setDefault: vi.fn(),
});

describe("buildAdditiveSections", () => {
  it.each([
    ["kimi", kimiProviderPresets, "Kimi"],
    ["kimi", kimiProviderPresets, "Kimi Global"],
    ["kimi", kimiProviderPresets, "Kimi For Coding"],
    ["kimi", kimiProviderPresets, "Kimi For Coding Global"],
    ["mcode", mcodeProviderPresets, "MiniMax en"],
    ["mcode", mcodeProviderPresets, "MiniMax"],
    ["dsh", dshProviderPresets, "DeepSeek"],
    ["opencode", opencodeProviderPresets, "OpenCode Go"],
    ["zcode", zcodeProviderPresets, "BigModel API Key"],
    ["zcode", zcodeProviderPresets, "Z.ai API Key"],
    ["stepcode", stepcodeProviderPresets, "StepFun"],
    ["stepcode", stepcodeProviderPresets, "StepFun en"],
  ] as const)(
    "only labels %s keys for its own platform (%#)",
    (app, presets, name) => {
      const preset = presets.find((p) => p.name === name)!;
      const settingsConfig: Provider["settingsConfig"] = structuredClone(
        preset.settingsConfig,
      );
      if (app === "kimi") settingsConfig.provider.api_key = "fixture";
      else (settingsConfig.options ?? settingsConfig).apiKey = "fixture";
      const sections = buildAdditiveSections({
        app,
        t,
        providers: [
          provider("key", { settingsConfig }),
          provider("empty", { settingsConfig: preset.settingsConfig }),
        ],
        isInConfig: () => false,
        actions: additiveActions(),
      });
      expect(item(sections, "key").chips[0].label).toBe(
        "providerCard.chip.official · API Key",
      );
      expect(item(sections, "empty").chips).toEqual([]);
      expect(item(sections, "key").deleteDisabledReason).toBeUndefined();
    },
  );

  it("lists CodeBuddy official sign-in cards under added / available, one added at a time", () => {
    const bound = (id: string, accountId?: string) =>
      provider(id, {
        category: "official",
        meta: accountId
          ? {
              authBinding: {
                source: "managed_account",
                authProvider: "codebuddy_oauth",
                accountId,
              },
            }
          : undefined,
      });
    const alice = bound("cb-alice", "1@www.codebuddy.cn");
    const bob = bound("cb-bob", "2@www.codebuddy.ai");
    const expired = bound("cb-expired", "3@www.codebuddy.ai");
    const gone = bound("cb-gone", "9@www.codebuddy.ai");
    const unbound = bound("cb-unbound");
    const model = provider("deepseek");
    const spare = provider("qwen");
    const actions = { ...additiveActions(), switchAccount: vi.fn() };
    const build = (currentAccountId: string | null, switchingId?: string) =>
      buildAdditiveSections({
        app: "codebuddy",
        t,
        providers: [model, alice, bob, expired, gone, unbound, spare],
        // 官方卡绝不按 models.json 判断（这里故意都说「在」，也不能影响分区）
        isInConfig: (p) => p.id !== "qwen",
        codebuddyAccounts: {
          status: "ready",
          currentAccountId,
          accounts: [
            { id: "1@www.codebuddy.cn", requiresReauth: false },
            { id: "2@www.codebuddy.ai", requiresReauth: false },
            { id: "3@www.codebuddy.ai", requiresReauth: true },
          ],
          switchingId,
        },
        actions,
      });
    const ids = (sections: ReturnType<typeof build>, key: string) =>
      sections
        .find((section) => section.key === key)!
        .items.map((entry) => entry.provider.id);

    let sections = build("1@www.codebuddy.cn");
    // 没有单独的官方分组
    expect(sections.map((section) => section.key)).toEqual([
      "added",
      "available",
    ]);
    expect(ids(sections, "added")).toEqual(["deepseek", "cb-alice"]);
    expect(ids(sections, "available")).toEqual([
      "cb-bob",
      "cb-expired",
      "cb-gone",
      "cb-unbound",
      "qwen",
    ]);

    // 已添加的官方卡：「移除」不可用（不替 CodeBuddy 登出），说明添加另一张即可切换
    expect(item(sections, "cb-alice")).toMatchObject({
      chips: [{ key: "official" }],
    });
    expect(item(sections, "cb-alice").status).toBeUndefined();
    const remove = button(sections, "cb-alice", "remove");
    expect(remove.disabledReason).toBe("codebuddy.official.removeHint");
    remove.onClick();
    expect(actions.remove).not.toHaveBeenCalled();

    // 可添加的官方卡：「添加」= 切到它绑定的账号，不走 models.json 的添加
    expect(button(sections, "cb-bob", "add").disabledReason).toBeUndefined();
    button(sections, "cb-bob", "add").onClick();
    expect(actions.switchAccount).toHaveBeenCalledWith(bob);
    expect(actions.add).not.toHaveBeenCalled();
    expect(button(sections, "cb-expired", "add").disabledReason).toBe(
      "codebuddy.official.expired",
    );
    expect(button(sections, "cb-gone", "add").disabledReason).toBe(
      "codebuddy.official.accountRemoved",
    );
    expect(item(sections, "cb-gone").chips.map((chip) => chip.key)).toEqual([
      "official",
      "accountDeleted",
    ]);
    expect(button(sections, "cb-unbound", "add").disabledReason).toBe(
      "codebuddy.official.unboundManaged",
    );
    // 模型卡照旧
    button(sections, "qwen", "add").onClick();
    expect(actions.add).toHaveBeenCalledWith(spare);

    // 正在添加时其他官方卡先等一等
    sections = build("1@www.codebuddy.cn", "cb-bob");
    expect(button(sections, "cb-bob", "add").disabledReason).toBe(
      "codebuddy.official.adding",
    );

    // 换成 bob 之后 alice 自动回到「可添加」
    sections = build("2@www.codebuddy.ai");
    expect(ids(sections, "added")).toEqual(["deepseek", "cb-bob"]);
    expect(ids(sections, "available")).toContain("cb-alice");

    // CodeBuddy 没登录（或正在登录新号）：没有官方卡在「已添加」
    sections = build(null);
    expect(ids(sections, "added")).toEqual(["deepseek"]);
  });

  it("keeps CodeBuddy without official cards to the two model sections", () => {
    const sections = buildAdditiveSections({
      app: "codebuddy",
      t,
      providers: [provider("deepseek")],
      isInConfig: () => true,
      actions: additiveActions(),
    });
    expect(sections.map((section) => section.key)).toEqual([
      "added",
      "available",
    ]);
  });

  it("lists Qoder model cards like Kimi and official account cards like CodeBuddy", () => {
    const account = (id: string, accountId: string) =>
      provider(id, {
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "qoder_oauth",
            accountId,
          },
        },
      });
    const alice = account("qoder-official-alice", "alice");
    const bob = account("qoder-official-bob", "bob");
    const gone = account("qoder-official-gone", "gone");
    const relay = provider("relay", {
      settingsConfig: {
        models: [{ model: "fast", displayName: "Fast" }, { model: "smart" }],
      },
    });
    const single = provider("single", {
      settingsConfig: { models: [{ model: "only" }] },
    });
    const spare = provider("spare");
    const actions = { ...additiveActions(), switchAccount: vi.fn() };
    const build = (
      currentId: string | null,
      accounts: Partial<
        NonNullable<
          Parameters<typeof buildAdditiveSections>[0]["qoderAccounts"]
        >
      > = {},
    ) =>
      buildAdditiveSections({
        app: "qoder",
        t,
        providers: [relay, single, spare, alice, bob, gone],
        isInConfig: (p) => p.id !== "spare",
        qoderCurrentId: currentId,
        qoderAccounts: {
          status: "ready",
          currentAccountId: "alice",
          accountIds: ["alice", "bob"],
          uncollectedLogin: null,
          ...accounts,
        },
        actions,
      });
    const ids = (sections: ReturnType<typeof build>, key: string) =>
      sections
        .find((section) => section.key === key)!
        .items.map((entry) => entry.provider.id);

    // 默认是某个模型卡：它不能移除、不能删；Qoder 登着的官方卡在「已添加」
    let sections = build("relay");
    expect(item(sections, alice.id).chips[0].label).toBe(
      "providerCard.chip.official · nav.auth",
    );
    expect(ids(sections, "added")).toEqual([
      "relay",
      "single",
      "qoder-official-alice",
    ]);
    expect(ids(sections, "available")).toEqual([
      "spare",
      "qoder-official-bob",
      "qoder-official-gone",
    ]);
    expect(item(sections, "relay").status?.label).toBe(
      "providerCard.status.default",
    );
    expect(button(sections, "relay", "remove").disabledReason).toBe(
      "providerCard.reason.defaultCannotRemove",
    );
    expect(item(sections, "relay").deleteDisabledReason).toBe(
      "providerCard.reason.inUseCannotDelete",
    );
    expect(item(sections, "relay").menuItems).toBeUndefined();

    // 其他模型卡：「设为默认」在「更多」里，多个模型时展开子菜单
    const singleDefault = item(sections, "single").menuItems![0];
    expect(singleDefault.submenu).toBeUndefined();
    singleDefault.onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(single, "only");
    button(sections, "single", "remove").onClick();
    expect(actions.remove).toHaveBeenCalledWith(single);
    button(sections, "spare", "add").onClick();
    expect(actions.add).toHaveBeenCalledWith(spare);

    // 登着的官方卡：不能移除（不替 Qoder 登出）、不能删；不是默认时可以设为默认（auto）
    expect(
      button(sections, "qoder-official-alice", "remove").disabledReason,
    ).toBe("qoder.official.removeHint");
    expect(item(sections, "qoder-official-alice").deleteDisabledReason).toBe(
      "qoder.accountManagedByQoder",
    );
    item(sections, "qoder-official-alice").menuItems![0].onSelect();
    expect(actions.setDefault).toHaveBeenLastCalledWith(alice);

    // 别的号：「添加」就是切号；已不在授权中心的号不能加
    button(sections, "qoder-official-bob", "add").onClick();
    expect(actions.switchAccount).toHaveBeenCalledWith(bob);
    expect(button(sections, "qoder-official-gone", "add").disabledReason).toBe(
      "qoder.official.accountMissing",
    );

    // 默认是 auto（官方卡）：模型卡都可以移除，官方卡显示「默认」、子菜单列出模型
    sections = build("qoder-official-alice");
    expect(item(sections, "qoder-official-alice").status?.label).toBe(
      "providerCard.status.default",
    );
    expect(item(sections, "qoder-official-alice").menuItems).toBeUndefined();
    expect(button(sections, "relay", "remove").disabledReason).toBeUndefined();
    const submenu = item(sections, "relay").menuItems![0].submenu!;
    expect(submenu.options.map((option) => option.label)).toEqual([
      "Fast",
      "smart",
    ]);
    submenu.options[1].onSelect();
    expect(actions.setDefault).toHaveBeenLastCalledWith(relay, "smart");

    // Qoder 登着还没收录的号：先收录才能切
    sections = build(null, {
      currentAccountId: null,
      uncollectedLogin: "carol",
    });
    expect(ids(sections, "added")).not.toContain("qoder-official-alice");
    expect(button(sections, "qoder-official-bob", "add").disabledReason).toBe(
      "qoder.official.collectFirst",
    );
    sections = build(null, { status: "loading" });
    expect(button(sections, "qoder-official-alice", "add").disabledReason).toBe(
      "qoder.official.statusLoading",
    );
  });

  it("splits added and available providers and keeps OMO to one at a time", () => {
    const omo = provider("omo", { category: "omo" });
    const otherOmo = provider("omo-2", { category: "omo" });
    const actions = additiveActions();
    const sections = buildAdditiveSections({
      app: "opencode",
      t,
      providers: [relay, backup, omo, otherOmo],
      isInConfig: (p) => p.id === "relay",
      currentOmoId: "omo",
      actions,
    });

    expect(sections.map((s) => [s.key, s.items.length])).toEqual([
      ["added", 2],
      ["available", 2],
    ]);
    button(sections, "relay", "remove").onClick();
    expect(actions.remove).toHaveBeenCalledWith(relay);
    // 已添加的卡白底、不再写「● 已添加 / 已启用」：灰底只给默认那一家
    for (const id of ["relay", "omo"]) {
      expect(item(sections, id).tone).toBeUndefined();
      expect(item(sections, id).status).toBeUndefined();
    }
    button(sections, "backup", "add").onClick();
    expect(actions.add).toHaveBeenCalledWith(backup);
    button(sections, "omo", "disable").onClick();
    expect(actions.disableOmo).toHaveBeenCalledWith(omo);
    expect(item(sections, "omo-2").buttons.map((b) => b.key)).toEqual([
      "enable",
    ]);
  });

  it("lets OpenClaw pick the default model and protects the current default", () => {
    const multi = provider("multi", {
      settingsConfig: {
        models: [{ id: "m-1", name: "Model 1" }, { id: "m-2" }],
      },
    });
    const actions = additiveActions();
    const sections = buildAdditiveSections({
      app: "openclaw",
      t,
      providers: [relay, multi],
      isInConfig: () => true,
      defaultModel: { providerId: "relay", model: "gpt" },
      defaultModelOptions: (p) =>
        (p.settingsConfig as { models?: { id: string; name?: string }[] })
          .models ?? [],
      actions,
    });

    expect(item(sections, "relay")).toMatchObject({
      tone: "direct",
      status: { label: "providerCard.status.default" },
    });
    expect(item(sections, "multi").tone).toBeUndefined();
    expect(item(sections, "multi").status).toBeUndefined();
    expect(button(sections, "relay", "remove").disabledReason).toBe(
      "providerCard.reason.defaultCannotRemove",
    );
    // 「设为默认」在「更多」菜单里，卡片主操作位只剩「移除」
    expect(item(sections, "multi").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    const setDefault = setDefaultItem(sections, "multi");
    expect(setDefault.submenu?.options.map((o) => [o.label, o.detail])).toEqual(
      [
        ["Model 1", "m-1"],
        ["m-2", undefined],
      ],
    );
    setDefault.submenu?.options[1].onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(multi, "m-2");
    expect(item(sections, "relay").menuItems).toBeUndefined();
  });

  it("offers only usable Step Code defaults and lets a single model repair a stale reference", () => {
    const actions = additiveActions();
    const reserved = "STEP-3.5-FLASH:high";
    const sectionsFor = (model: string, ids: string[]) =>
      buildAdditiveSections({
        app: "stepcode",
        t,
        providers: [relay],
        isInConfig: () => true,
        defaultModel: { providerId: relay.id, model },
        defaultModelOptions: () => ids.map((id) => ({ id })),
        stepcodeReservedModelIds: [reserved],
        actions,
      });
    const repair = setDefaultItem(
      sectionsFor("model-a", ["model-b"]),
      relay.id,
    );
    expect(repair.submenu).toBeUndefined();
    repair.onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(relay, "model-b");
    expect(
      item(sectionsFor("model-b", ["model-b", reserved]), relay.id).menuItems,
    ).toBeUndefined();
    expect(
      item(sectionsFor("model-b", [reserved]), relay.id).menuItems,
    ).toBeUndefined();
    const choose = setDefaultItem(
      sectionsFor("model-b", [reserved, "model-b", "model-c"]),
      relay.id,
    );
    expect(choose.submenu?.options.map((m) => m.key)).toEqual([
      "model-b",
      "model-c",
    ]);
  });

  it("shows the Step Code official card like other apps' official and default cards", () => {
    const official = provider("step-official", {
      category: "official",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: "stepcode_oauth",
          accountId: "1@step_plan",
        },
      },
    });
    const actions = { ...additiveActions(), switchAccount: vi.fn() };
    const sectionsFor = (providerId: string, model: string) =>
      buildAdditiveSections({
        app: "stepcode",
        t,
        providers: [official, relay],
        isInConfig: () => true,
        defaultModel: { providerId, model },
        stepcodeAccounts: {
          status: "ready",
          currentAccountId: "1@step_plan",
          accounts: [{ id: "1@step_plan", requiresReauth: false }],
        },
        actions,
      });

    // 默认卡：和第三方卡一样标出默认模型，菜单里不再有「设为默认」
    const current = sectionsFor("step", "step-5");
    expect(item(current, official.id).chips?.map((chip) => chip.key)).toEqual([
      "official",
      "defaultModel",
    ]);
    expect(item(current, official.id).menuItems).toBeUndefined();

    // 登录着但不是默认：「移除」不可用，「设为默认」收在菜单里
    const other = sectionsFor(relay.id, "m-1");
    expect(item(other, official.id).chips?.map((chip) => chip.key)).toEqual([
      "official",
    ]);
    expect(button(other, official.id, "remove").disabledReason).toBe(
      "stepcode.official.removeHint",
    );
    setDefaultItem(other, official.id).onSelect();
    expect(actions.switchAccount).toHaveBeenCalledWith(official);
  });

  it("lets OpenCode set the top-level default model without blocking removal", () => {
    const multi = provider("multi");
    const actions = additiveActions();
    const sections = buildAdditiveSections({
      app: "opencode",
      t,
      providers: [relay, multi],
      isInConfig: () => true,
      defaultModel: { providerId: "relay", model: "vendor/gpt" },
      defaultModelOptions: (p) =>
        p.id === "multi" ? [{ id: "m-1", name: "Model 1" }, { id: "m-2" }] : [],
      actions,
    });

    expect(item(sections, "relay")).toMatchObject({
      tone: "direct",
      status: { label: "providerCard.status.default" },
    });
    expect(
      item(sections, "relay").chips.some((c) => c.key === "defaultModel"),
    ).toBe(true);
    expect(button(sections, "relay", "remove").disabledReason).toBeUndefined();
    const setDefault = setDefaultItem(sections, "multi");
    setDefault.onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(multi, "m-1");
    setDefault.submenu?.options[1].onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(multi, "m-2");
    // relay 不是默认时也没有声明模型（内置供应商）：不给「设为默认」
    const other = buildAdditiveSections({
      app: "opencode",
      t,
      providers: [relay],
      isInConfig: () => true,
      defaultModel: null,
      defaultModelOptions: () => [],
      actions,
    });
    expect(item(other, "relay").buttons.map((b) => b.key)).toEqual(["remove"]);
    expect(item(other, "relay").menuItems).toBeUndefined();
  });

  it("reads OpenCode models from a stored full config as the backend does", () => {
    const models = {
      "m-1": { name: "Model 1" },
      "": {},
      off: { disabled: true },
      "m-2": {},
    };
    expect(getOpencodeDeclaredModels("relay", { models })).toEqual([
      { id: "m-1", name: "Model 1" },
      { id: "m-2", name: undefined },
    ]);
    expect(
      getOpencodeDeclaredModels("relay", {
        $schema: "https://opencode.ai/config.json",
        providers: { relay: { models: { native: {} } } },
        provider: { relay: { models: { legacy: {} } } },
      }).map((m) => m.id),
    ).toEqual(["native"]);
    expect(
      getOpencodeDeclaredModels("relay", {
        provider: { relay: { models: { legacy: {} } } },
      }).map((m) => m.id),
    ).toEqual(["legacy"]);
    expect(getOpencodeDeclaredModels("relay", { options: {} })).toEqual([]);
  });

  it("keeps Hermes-managed providers read-only", () => {
    const managed = provider("managed");
    const sections = buildAdditiveSections({
      app: "hermes",
      t,
      providers: [relay, managed],
      isInConfig: () => true,
      hermesCurrentId: "relay",
      isHermesManaged: (p) => p.id === "managed",
      actions: additiveActions(),
    });

    expect(button(sections, "relay", "remove").disabledReason).toBe(
      "providerCard.reason.defaultCannotRemove",
    );
    expect(item(sections, "relay").tone).toBe("direct");
    expect(item(sections, "managed").tone).toBeUndefined();
    expect(item(sections, "managed")).toMatchObject({
      dim: true,
      editDisabledReason: "provider.managedByHermesHint",
      deleteDisabledReason: "provider.managedByHermesHint",
    });
    expect(
      item(sections, "managed").menuItems?.find(
        (action) => action.key === "setDefault",
      )?.disabledReason,
    ).toBe("provider.managedByHermesHint");
  });

  it("puts Hermes set-default in the more menu like other additive apps", () => {
    const other = provider("other");
    const actions = additiveActions();
    const sections = buildAdditiveSections({
      app: "hermes",
      t,
      providers: [relay, other],
      isInConfig: () => true,
      hermesCurrentId: "relay",
      actions,
    });

    expect(item(sections, "relay").status?.label).toBe(
      "providerCard.status.default",
    );
    expect(item(sections, "relay").menuItems).toBeUndefined();
    expect(item(sections, "other").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    item(sections, "other")
      .menuItems?.find((action) => action.key === "setDefault")
      ?.onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(other);
  });

  it("lets official Kimi accounts edit models and leave Kimi, but not be deleted while there", () => {
    const accounts = ["managed:kimi-code", "kimi-code-ccs-second"].map((id) =>
      provider(id, {
        settingsConfig: {
          provider: { type: "kimi", oauth: { key: `oauth/${id}` } },
        },
      }),
    );
    const sections = buildAdditiveSections({
      app: "kimi",
      t,
      providers: [...accounts, relay],
      isInConfig: () => true,
      kimiCurrentId: accounts[0].id,
      actions: additiveActions(),
    });
    for (const account of accounts) {
      const presentation = item(sections, account.id);
      expect(presentation.editDisabledReason).toBeUndefined();
      expect(presentation.deleteDisabledReason).toBe("kimi.oauth.managedHint");
    }
    // 只有正在用的那个号不能移除
    expect(button(sections, accounts[0].id, "remove").disabledReason).toBe(
      "providerCard.reason.defaultCannotRemove",
    );
    expect(
      button(sections, accounts[1].id, "remove").disabledReason,
    ).toBeUndefined();
    expect(
      item(sections, accounts[1].id).menuItems?.find(
        (action) => action.key === "setDefault",
      )?.disabledReason,
    ).toBeUndefined();
    expect(item(sections, "relay").editDisabledReason).toBeUndefined();
  });

  it("allows deleting a saved official Kimi account after its native node is removed", () => {
    const account = provider("managed:kimi-code", {
      settingsConfig: {
        provider: { type: "kimi", oauth: { key: "oauth/kimi-code" } },
      },
    });
    const sections = buildAdditiveSections({
      app: "kimi",
      t,
      providers: [account],
      isInConfig: () => false,
      kimiCurrentId: account.id,
      actions: additiveActions(),
    });
    const presentation = item(sections, account.id);
    expect(presentation.deleteDisabledReason).toBeUndefined();
    expect(presentation.menuItems).toBeUndefined();
    expect(presentation.status).toBeUndefined();
    expect(presentation.buttons.map((b) => b.key)).toEqual(["add"]);
  });

  it("gives Kimi add and remove buttons and a set-default menu item", () => {
    const current = provider("current");
    const other = provider("other");
    const saved = provider("saved");
    const actions = additiveActions();
    const sections = buildAdditiveSections({
      app: "kimi",
      t,
      providers: [current, other, saved],
      isInConfig: (p) => p.id !== "saved",
      kimiCurrentId: "current",
      actions,
    });

    // 未添加：只有「添加」，不顺带切换
    expect(sections[1].items.map((entry) => entry.provider.id)).toEqual([
      "saved",
    ]);
    button(sections, "saved", "add").onClick();
    expect(actions.add).toHaveBeenCalledWith(saved);
    expect(actions.setDefault).not.toHaveBeenCalled();

    // 已添加、不在用：卡上只有「移除」，「设为默认」在「更多」菜单里
    expect(item(sections, "other").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    item(sections, "other")
      .menuItems?.find((action) => action.key === "setDefault")
      ?.onSelect();
    expect(actions.setDefault).toHaveBeenCalledWith(other);
    button(sections, "other", "remove").onClick();
    expect(actions.remove).toHaveBeenCalledWith(other);

    // 在用的那家：不能移除
    expect(item(sections, "current").buttons.map((b) => b.key)).toEqual([
      "remove",
    ]);
    expect(button(sections, "current", "remove").disabledReason).toBe(
      "providerCard.reason.defaultCannotRemove",
    );
    expect(item(sections, "current").menuItems).toBeUndefined();
  });

  it("keeps Copilot official cards as launchers and makes BYOK cards additive", () => {
    const byokConfig = {
      provider: { type: "openai", baseUrl: "https://api.example.com/v1" },
      models: [{ id: "m" }],
    };
    const login = provider("login", {
      settingsConfig: { env: { COPILOT_MODEL: "gpt-5.4" } },
    });
    const current = provider("current", { settingsConfig: byokConfig });
    const other = provider("other", { settingsConfig: byokConfig });
    const saved = provider("saved", { settingsConfig: byokConfig });
    const actions = { ...additiveActions(), openTerminal: vi.fn() };
    const sections = buildAdditiveSections({
      app: "copilot",
      t,
      providers: [login, current, other, saved],
      isInConfig: (p) => p.id === "current" || p.id === "other",
      copilotDefaultId: "current",
      actions,
    });

    // 官方卡并进「已添加」排在最前，仍只有「打开终端」
    expect(sections.map((section) => section.key)).toEqual([
      "added",
      "available",
    ]);
    expect(sections[0].items.map((entry) => entry.provider.id)).toEqual([
      "login",
      "current",
      "other",
    ]);
    expect(item(sections, "login").chips[0].label).toBe(
      "providerCard.chip.official · providerCard.chip.nativeLogin",
    );
    expect(item(sections, "login").buttons.map((b) => b.key)).toEqual([
      "openTerminal",
    ]);
    button(sections, "login", "openTerminal").onClick();
    expect(actions.openTerminal).toHaveBeenCalledWith(login);
    expect(actions.add).not.toHaveBeenCalled();

    button(sections, "saved", "add").onClick();
    expect(actions.add).toHaveBeenCalledWith(saved);
    button(sections, "other", "remove").onClick();
    expect(actions.remove).toHaveBeenCalledWith(other);
    // Copilot 里没有「设为默认」：换默认模型在 copilot 的 /model 里
    expect(item(sections, "other").menuItems).toBeUndefined();

    // 默认那家：标「默认」，不能移除也不能删
    expect(item(sections, "current").status?.label).toBe(
      "providerCard.status.default",
    );
    expect(button(sections, "current", "remove").disabledReason).toBe(
      "copilot.defaultCannotRemove",
    );
    expect(item(sections, "current").deleteDisabledReason).toBe(
      "copilot.defaultCannotRemove",
    );
  });

  it("keeps only the added and available groups when there is no Copilot official card", () => {
    const sections = buildAdditiveSections({
      app: "copilot",
      t,
      providers: [
        provider("relay", {
          settingsConfig: { provider: { baseUrl: "http://x/v1" }, models: [] },
        }),
      ],
      isInConfig: () => false,
      actions: additiveActions(),
    });
    expect(sections.map((section) => section.key)).toEqual([
      "added",
      "available",
    ]);
  });

  it("blocks every Pi change while Pi's current state is unavailable", () => {
    const sections = buildAdditiveSections({
      app: "pi",
      t,
      providers: [relay],
      isInConfig: () => false,
      piStateUnavailable: true,
      actions: additiveActions(),
    });

    expect(button(sections, "relay", "enable")).toMatchObject({
      label: "providerCard.action.enable",
      disabledReason: "pi.current.stateUnavailableHint",
    });
    expect(item(sections, "relay").deleteDisabledReason).toBe(
      "pi.current.stateUnavailableHint",
    );
  });

  it("blocks every Oh My Pi change while its current state is unavailable", () => {
    const sections = buildAdditiveSections({
      app: "omp",
      t,
      providers: [relay],
      isInConfig: () => false,
      piStateUnavailable: true,
      actions: additiveActions(),
    });

    expect(button(sections, "relay", "enable")).toMatchObject({
      label: "providerCard.action.enable",
      disabledReason: "omp.current.stateUnavailableHint",
    });
    expect(item(sections, "relay").deleteDisabledReason).toBe(
      "omp.current.stateUnavailableHint",
    );
  });
});

describe("buildAdditiveSections — WorkBuddy official sign-in", () => {
  const wbCard = (id: string, accountId?: string) =>
    provider(id, {
      category: "official",
      meta: accountId
        ? {
            authBinding: {
              source: "managed_account",
              authProvider: "workbuddy_account",
              accountId,
            },
          }
        : undefined,
    });
  const custom = provider("custom", { meta: { liveConfigManaged: true } });
  const base = (overrides: Record<string, unknown> = {}) => ({
    edition: "cn" as const,
    accountIds: new Set(["u-1", "u-2"]) as ReadonlySet<string>,
    currentAccountId: "u-1" as string | null,
    running: false,
    switching: false,
    ...overrides,
  });
  const build = (state = base(), providers = [wbCard("a", "u-1")]) => {
    const actions = {
      add: vi.fn(),
      remove: vi.fn(),
      disableOmo: vi.fn(),
      setDefault: vi.fn(),
      switchAccount: vi.fn(),
    };
    const sections = buildAdditiveSections({
      app: "workbuddy",
      t,
      providers: [custom, ...providers],
      isInConfig: (p) => p.meta?.liveConfigManaged === true,
      workbuddyOfficial: state,
      actions,
    });
    return { sections, actions };
  };

  it("puts the signed-in official card in Added and the others in Available, with custom models", () => {
    const { sections } = build(base(), [
      wbCard("a", "u-1"),
      wbCard("b", "u-2"),
    ]);
    expect(
      sections.map((s) => [s.key, s.items.map((i) => i.provider.id)]),
    ).toEqual([
      ["added", ["custom", "a"]],
      ["available", ["b"]],
    ]);
    // 自定义模型卡的「移除」不变
    expect(button(sections, "custom", "remove").disabledReason).toBeUndefined();
  });

  it("keeps at most one official card in Added per active account", () => {
    const { sections } = build(base({ currentAccountId: "u-2" }), [
      wbCard("a", "u-1"),
      wbCard("b", "u-2"),
      wbCard("c", "u-1"),
    ]);
    const added = sections.find((s) => s.key === "added")!;
    expect(added.items.map((i) => i.provider.id)).toEqual(["custom", "b"]);
  });

  it("flags an official card bound to the other WorkBuddy edition", () => {
    const { sections } = build(
      base({
        edition: "cn",
        accountIds: new Set(["u-1"]),
        currentAccountId: "u-1",
      }),
      [wbCard("cn", "u-1"), wbCard("ai-card", "ai:u-1")],
    );
    expect(
      sections.map((s) => [s.key, s.items.map((i) => i.provider.id)]),
    ).toEqual([
      ["added", ["custom", "cn"]],
      ["available", ["ai-card"]],
    ]);
    expect(item(sections, "ai-card").chips.map((c) => c.key)).toContain(
      "otherEdition",
    );
    expect(button(sections, "ai-card", "add").disabledReason).toBe(
      "workbuddy.official.otherEditionHint",
    );
  });

  it("does not let the in-use official card be removed on its own", () => {
    const { sections, actions } = build(base(), [wbCard("a", "u-1")]);
    const remove = button(sections, "a", "remove");
    expect(remove.disabledReason).toBe("workbuddy.official.onlyOne");
    expect(item(sections, "a").status).toBeUndefined();
    remove.onClick();
    expect(actions.remove).not.toHaveBeenCalled();
    expect(actions.switchAccount).not.toHaveBeenCalled();
  });

  it("switches to the bound account when another official card is added", () => {
    const card = wbCard("b", "u-2");
    const { sections, actions } = build(base(), [card]);
    const add = button(sections, "b", "add");
    expect(add.label).toBe("providerCard.action.add");
    expect(add.disabledReason).toBeUndefined();
    add.onClick();
    expect(actions.switchAccount).toHaveBeenCalledWith(card);
    expect(actions.add).not.toHaveBeenCalled();
  });

  it("asks to quit WorkBuddy before adding while it is running", () => {
    const { sections } = build(base({ running: true }), [wbCard("b", "u-2")]);
    expect(button(sections, "b", "add").disabledReason).toBe(
      "workbuddy.official.quitFirst",
    );
  });

  it("cannot add a card whose account was deleted", () => {
    const { sections } = build(base(), [wbCard("gone", "u-9")]);
    expect(button(sections, "gone", "add").disabledReason).toBe(
      "workbuddy.official.accountRemoved",
    );
    expect(item(sections, "gone").chips.map((c) => c.key)).toContain(
      "accountMissing",
    );
    // 账号删了，即便 id 恰好对得上当前登录也不进「已添加」
    const unset = build(base(), [wbCard("none")]).sections;
    expect(button(unset, "none", "add").disabledReason).toBe(
      "workbuddy.official.unboundManaged",
    );
  });
});

describe("queueMoveSortUpdates", () => {
  it("swaps the two positions of a sorted queue", () => {
    expect(
      queueMoveSortUpdates(
        [
          { providerId: "a", sortIndex: 1 },
          { providerId: "b", sortIndex: 4 },
        ],
        {},
        "b",
        -1,
      ),
    ).toEqual([
      { id: "b", sortIndex: 1 },
      { id: "a", sortIndex: 4 },
    ]);
  });

  it("keeps positions distinct when sort indexes tie", () => {
    expect(
      queueMoveSortUpdates(
        [
          { providerId: "a", sortIndex: 2 },
          { providerId: "b", sortIndex: 2 },
        ],
        {},
        "b",
        -1,
      ),
    ).toEqual([
      { id: "b", sortIndex: 2 },
      { id: "a", sortIndex: 3 },
    ]);
  });

  it("keeps positions distinct when an unsorted provider falls back onto a used index", () => {
    // b 没有 sortIndex，用下标 1 兜底，正好撞上 a 的 1
    expect(
      queueMoveSortUpdates(
        [{ providerId: "a", sortIndex: 1 }, { providerId: "b" }],
        {},
        "b",
        -1,
      ),
    ).toEqual([
      { id: "b", sortIndex: 1 },
      { id: "a", sortIndex: 2 },
    ]);
  });

  it("returns null when the move would leave the queue", () => {
    const items = [
      { providerId: "a", sortIndex: 0 },
      { providerId: "b", sortIndex: 1 },
    ];
    expect(queueMoveSortUpdates(items, {}, "a", -1)).toBeNull();
    expect(queueMoveSortUpdates(items, {}, "b", 1)).toBeNull();
    expect(queueMoveSortUpdates(items, {}, "x", 1)).toBeNull();
  });
});

describe("Antigravity switch cards", () => {
  it("switch the gateway directly: in use, switch, and no routing chips", () => {
    const { sections, input } = build({
      app: "agy",
      active: "direct",
      view: "direct",
      providers: [official, relay],
      directId: "relay",
      serviceRunning: false,
    });
    expect(item(sections, "relay").status?.label).toBe(
      "providerCard.status.inUse",
    );
    expect(item(sections, "relay").deleteDisabledReason).toBe(
      "providerCard.reason.inUseCannotDelete",
    );
    expect(item(sections, "official").chips.map((chip) => chip.key)).toEqual([
      "official",
    ]);
    button(sections, "official", "switch").onClick();
    expect(input.actions.switchDirect).toHaveBeenCalledWith(official);
  });
});

describe("official account card management", () => {
  const boundCard = (app: SwitchModeInput["app"]) =>
    provider("bound", {
      category: "official",
      meta: {
        authBinding: {
          source: "managed_account",
          authProvider: OFFICIAL_AUTH_TARGET_BY_APP[app]!,
          accountId: "account",
        },
      },
    });

  it.each(["claude", "codex", "grokbuild", "agy"] as const)(
    "protects bound %s cards in every mode while retaining native-login cards",
    (app) => {
      const settingsConfig =
        app === "codex"
          ? { auth: {} }
          : app === "claude"
            ? { env: { ANTHROPIC_MODEL: "test" } }
            : {};
      const card = boundCard(app);
      for (const view of ["direct", "route", "stack"] as AppMode[]) {
        const { sections } = build({
          app,
          active: "direct",
          view,
          providers: [
            card,
            { ...official, settingsConfig },
            relay,
            provider("desktop", {
              category: "official",
              meta: { grokDesktopAccountId: "fixture" },
            }),
          ],
        });
        expect(item(sections, "bound").chips[0].label).toBe(
          "providerCard.chip.official · nav.auth",
        );
        expect(item(sections, "official").chips[0].label).toBe(
          "providerCard.chip.official · providerCard.chip.nativeLogin",
        );
        expect(item(sections, "bound").deleteDisabledReason).toBe(
          "provider.form.officialManaged.deleteHint",
        );
        if (app === "grokbuild") {
          expect(item(sections, "desktop").chips[0].label).toBe(
            "providerCard.chip.official · providerCard.chip.nativeLogin",
          );
          expect(
            item(sections, "desktop").deleteDisabledReason,
          ).toBeUndefined();
        }
        expect(item(sections, "official").deleteDisabledReason).toBeUndefined();
      }
    },
  );
  it.each(["copilot", "workbuddy", "codebuddy", "stepcode"] as const)(
    "protects %s account cards in additive lists",
    (app) => {
      const card = boundCard(app);
      const sections = buildAdditiveSections({
        app,
        t,
        providers: [card],
        isInConfig: () => false,
        actions: additiveActions(),
      });
      expect(item(sections, "bound").chips[0].label).toBe(
        "providerCard.chip.official · nav.auth",
      );
      expect(item(sections, "bound").deleteDisabledReason).toBe(
        "provider.form.officialManaged.deleteHint",
      );
    },
  );
});
