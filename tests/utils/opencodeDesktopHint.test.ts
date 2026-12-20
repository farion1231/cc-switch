import { describe, expect, it, vi } from "vitest";
import type { TFunction } from "i18next";
import {
  OPENCODE_DESKTOP_STATUS_QUERY_KEY,
  isOpencodeProviderIdLiveInCache,
  isOpencodeProviderLiveInCache,
  opencodeDesktopRestartDescription,
} from "@/utils/opencodeDesktopHint";
import { createTestQueryClient } from "../utils/testQueryClient";

const t = vi.fn(
  (key: string, options?: { defaultValue?: string }) =>
    options?.defaultValue ?? key,
) as unknown as TFunction;

describe("opencodeDesktopRestartDescription", () => {
  it("returns the restart hint only for opencode when OpenCode Desktop is installed", () => {
    const client = createTestQueryClient();
    expect(
      opencodeDesktopRestartDescription(client, "opencode", t),
    ).toBeUndefined();

    client.setQueryData(OPENCODE_DESKTOP_STATUS_QUERY_KEY, {
      supported: true,
      installed: false,
      version: null,
      installPath: null,
    });
    expect(
      opencodeDesktopRestartDescription(client, "opencode", t),
    ).toBeUndefined();

    client.setQueryData(OPENCODE_DESKTOP_STATUS_QUERY_KEY, {
      supported: true,
      installed: true,
      version: "2.6.4",
      installPath: "/Applications/OpenCode.app",
    });
    expect(
      opencodeDesktopRestartDescription(client, "claude", t),
    ).toBeUndefined();
    expect(opencodeDesktopRestartDescription(client, "opencode", t)).toBe(
      "新开的 OpenCode CLI 立即生效；OpenCode Desktop 需重启后生效",
    );
  });
});

describe("isOpencodeProviderLiveInCache", () => {
  it("checks live provider IDs and falls back to meta.liveConfigManaged when cache is absent", () => {
    const client = createTestQueryClient();
    expect(isOpencodeProviderLiveInCache(client, { id: "a" })).toBe(true);
    expect(
      isOpencodeProviderLiveInCache(client, {
        id: "a",
        meta: { liveConfigManaged: false },
      }),
    ).toBe(false);

    client.setQueryData(["opencodeLiveProviderIds"], ["live-1"]);
    expect(isOpencodeProviderLiveInCache(client, { id: "live-1" })).toBe(true);
    expect(isOpencodeProviderLiveInCache(client, { id: "db-only" })).toBe(
      false,
    );
  });

  it("checks current OMO and OMO Slim provider IDs separately", () => {
    const client = createTestQueryClient();
    client.setQueryData(["omo", "current-provider-id"], "omo-1");
    client.setQueryData(["omo-slim", "current-provider-id"], "slim-1");

    expect(
      isOpencodeProviderLiveInCache(client, { id: "omo-1", category: "omo" }),
    ).toBe(true);
    expect(
      isOpencodeProviderLiveInCache(client, { id: "omo-2", category: "omo" }),
    ).toBe(false);
    expect(
      isOpencodeProviderLiveInCache(client, {
        id: "slim-1",
        category: "omo-slim",
      }),
    ).toBe(true);
    expect(
      isOpencodeProviderLiveInCache(client, {
        id: "slim-2",
        category: "omo-slim",
      }),
    ).toBe(false);
  });
});

describe("isOpencodeProviderIdLiveInCache", () => {
  it("matches standard live IDs as well as current OMO and OMO Slim IDs", () => {
    const client = createTestQueryClient();
    client.setQueryData(["opencodeLiveProviderIds"], ["live-1"]);
    client.setQueryData(["omo", "current-provider-id"], "omo-1");
    client.setQueryData(["omo-slim", "current-provider-id"], "slim-1");

    expect(isOpencodeProviderIdLiveInCache(client, "live-1")).toBe(true);
    expect(isOpencodeProviderIdLiveInCache(client, "omo-1")).toBe(true);
    expect(isOpencodeProviderIdLiveInCache(client, "slim-1")).toBe(true);
    expect(isOpencodeProviderIdLiveInCache(client, "db-only")).toBe(false);
  });
});
