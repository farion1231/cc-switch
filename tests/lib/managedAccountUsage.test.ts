import { describe, expect, it } from "vitest";
import type { Provider } from "@/types";
import {
  findManagedAccountUsers,
  groupUsersByApp,
} from "@/lib/managedAccountUsage";

import { isDshCodexOAuthRoute } from "@/lib/authBinding";

const provider = (
  id: string,
  extra: Partial<Provider> = {},
  settingsConfig: Record<string, unknown> = {},
): Provider =>
  ({
    id,
    name: id,
    settingsConfig,
    ...extra,
  }) as Provider;

const byId = (...list: Provider[]) =>
  Object.fromEntries(list.map((p) => [p.id, p]));

describe("findManagedAccountUsers", () => {
  const claude = byId(
    // 指定了 a1
    provider("bound-a1", {
      meta: {
        providerType: "github_copilot",
        authBinding: {
          source: "managed_account",
          authProvider: "github_copilot",
          accountId: "a1",
        },
      },
    }),
    // 旧字段 githubAccountId 指定了 a2
    provider("legacy-a2", {
      meta: { providerType: "github_copilot", githubAccountId: "a2" },
    }),
    // 没指定：跟着默认账号
    provider("follows-default", { meta: { providerType: "github_copilot" } }),
    // 没写 providerType 的旧卡按地址认
    provider(
      "by-url",
      {},
      { env: { ANTHROPIC_BASE_URL: "https://api.githubcopilot.com" } },
    ),
    // 别的服务
    provider("xai", { meta: { providerType: "xai_oauth" } }),
    // 普通供应商
    provider("plain", {}, { env: { ANTHROPIC_BASE_URL: "https://x.test" } }),
  );

  it("counts bound providers and default followers for the default account", () => {
    const users = findManagedAccountUsers("github_copilot", ["a1"], "a1", {
      claude,
    });
    expect(users.map((u) => [u.providerId, u.viaDefault])).toEqual([
      ["bound-a1", false],
      ["follows-default", true],
      ["by-url", true],
    ]);
  });

  it("counts only bound providers for a non-default account", () => {
    const users = findManagedAccountUsers("github_copilot", ["a2"], "a1", {
      claude,
    });
    expect(users.map((u) => u.providerId)).toEqual(["legacy-a2"]);
  });

  it("collects every provider when removing all accounts", () => {
    const users = findManagedAccountUsers(
      "github_copilot",
      ["a1", "a2"],
      "a1",
      { claude },
    );
    expect(users.map((u) => u.providerId)).toEqual([
      "bound-a1",
      "legacy-a2",
      "follows-default",
      "by-url",
    ]);
  });

  it("finds bound Grok cards without counting the CLI's own login", () => {
    const grokbuild = byId(
      provider("grok-bound", {
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "xai_oauth",
            accountId: "x1",
          },
        },
      }),
      provider("grok-cli", { category: "official" }),
    );
    const users = findManagedAccountUsers("xai_oauth", ["x1"], "x1", {
      grokbuild,
    });
    expect(users.map((u) => [u.appId, u.providerId, u.viaDefault])).toEqual([
      ["grokbuild", "grok-bound", false],
    ]);
    expect(groupUsersByApp(users)).toEqual([
      { appId: "grokbuild", names: ["grok-bound"] },
    ]);
  });

  it("does not count an unbound Codex official card (it uses Codex's own login)", () => {
    const codex = byId(
      provider(
        "codex-official",
        { category: "official", meta: { providerType: "codex_oauth" } },
        { auth: {}, config: "" },
      ),
      provider(
        "codex-managed",
        {
          category: "official",
          meta: {
            providerType: "codex_oauth",
            authBinding: {
              source: "managed_account",
              authProvider: "codex_oauth",
              accountId: "c1",
            },
          },
        },
        { auth: {}, config: "" },
      ),
    );
    const desktop = byId(
      provider("desktop-chatgpt", { meta: { providerType: "codex_oauth" } }),
    );

    const users = findManagedAccountUsers("codex_oauth", ["c1"], "c1", {
      codex,
      "claude-desktop": desktop,
    });
    expect(users.map((u) => [u.appId, u.providerId])).toEqual([
      ["claude-desktop", "desktop-chatgpt"],
      ["codex", "codex-managed"],
    ]);
    expect(groupUsersByApp(users)).toEqual([
      { appId: "claude-desktop", names: ["desktop-chatgpt"] },
      { appId: "codex", names: ["codex-managed"] },
    ]);
  });
});

describe("findManagedAccountUsers — WorkBuddy", () => {
  it("counts official sign-in cards bound to the account, never via default", () => {
    const card = (id: string, accountId: string) =>
      provider(id, {
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "workbuddy_account",
            accountId,
          },
        },
      });
    const workbuddy = byId(
      card("wb-a", "u-1"),
      card("wb-b", "u-2"),
      provider("custom"),
    );
    const users = findManagedAccountUsers("workbuddy_account", ["u-1"], "u-1", {
      workbuddy,
    });
    expect(users.map((u) => [u.appId, u.providerId, u.viaDefault])).toEqual([
      ["workbuddy", "wb-a", false],
    ]);
    expect(groupUsersByApp(users)).toEqual([
      { appId: "workbuddy", names: ["wb-a"] },
    ]);
  });
});

describe("findManagedAccountUsers — CodeBuddy", () => {
  it("counts official sign-in cards bound to the account, never via default", () => {
    const card = (id: string, accountId: string) =>
      provider(id, {
        category: "official",
        meta: {
          authBinding: {
            source: "managed_account",
            authProvider: "codebuddy_oauth",
            accountId,
          },
        },
      });
    const codebuddy = byId(
      card("cb-a", "100@www.codebuddy.cn"),
      card("cb-b", "200@www.codebuddy.ai"),
      provider("custom"),
    );
    const users = findManagedAccountUsers(
      "codebuddy_oauth",
      ["100@www.codebuddy.cn"],
      "100@www.codebuddy.cn",
      { codebuddy },
    );
    expect(users.map((u) => [u.appId, u.providerId, u.viaDefault])).toEqual([
      ["codebuddy", "cb-a", false],
    ]);
    expect(groupUsersByApp(users)).toEqual([
      { appId: "codebuddy", names: ["cb-a"] },
    ]);
  });
});

describe("DSH native versus custom Codex editor", () => {
  it.each([
    [{}, true],
    [
      { name: "Codex", options: { baseURL: null, apiKey: "", headers: {} } },
      true,
    ],
    [{ api: "openai-responses" }, false],
    [{ api: {} }, false],
    [{ headers: [] }, false],
    [{ api: "  ", headers: {} }, true],
    [{ baseURL: "https://example.invalid" }, false],
    [{ options: { baseURL: "https://example.invalid" } }, false],
    [{ headers: { "X-Route": "custom" } }, false],
    [{ apiKeyEnv: "CUSTOM_KEY" }, false],
  ])("preserves the editor for connection overrides %j", (settings, native) => {
    expect(isDshCodexOAuthRoute("dsh", "openai-codex", settings)).toBe(native);
  });
});
