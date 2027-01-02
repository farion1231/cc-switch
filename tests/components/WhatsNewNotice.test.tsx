import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WhatsNewEntry } from "@/lib/whatsNew";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  getAll: vi.fn(),
  save: vi.fn(),
  openExternal: vi.fn(),
  version: "4.0.4",
  settings: undefined as
    | {
        onboardingTourSeen?: boolean;
        setupTourSeen?: boolean;
        newLayoutNoticeConfirmed?: boolean;
        whatsNewSeenVersion?: string;
        disabledFeatures?: string[];
      }
    | undefined,
  entries: [] as WhatsNewEntry[],
}));

vi.mock("@/lib/api", () => ({
  providersApi: { getAll: mocks.getAll },
  settingsApi: { save: mocks.save, openExternal: mocks.openExternal },
}));
vi.mock("@/lib/query", () => ({
  useSettingsQuery: () => ({ data: mocks.settings }),
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: async () => mocks.version,
}));
vi.mock("@/lib/whatsNew", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/whatsNew")>()),
  get WHATS_NEW_ENTRIES() {
    return mocks.entries;
  },
}));

// 年度报告本体有自己的测试，这里只看入口有没有出现、点了有没有打开
vi.mock("@/components/usage/annual-report/AnnualReportModal", () => ({
  AnnualReportModal: () => <div data-testid="annual-report-modal" />,
}));
// 入口按钮的颗粒贴图要画布，jsdom 没有
vi.mock("@/components/usage/annual-report/AnnualFlowingNoiseBg", () => ({
  useGrainNoiseDataUrl: () => null,
}));

import { WhatsNewNotice } from "@/components/WhatsNewDialog";
import { hideAnnualReportShortcut } from "@/components/usage/annual-report/annualReportShortcut";

const entry = (version: string, ...texts: string[]): WhatsNewEntry => ({
  version,
  items: texts.map((text) => ({
    type: "fix",
    zh: text,
    "zh-TW": text,
    en: `${text}-en`,
    ja: `${text}-ja`,
  })),
});

function renderNotice() {
  const client = createTestQueryClient();
  return render(
    <QueryClientProvider client={client}>
      <WhatsNewNotice />
    </QueryClientProvider>,
  );
}

const title = () => screen.queryByText("whatsNew.updatedTo");

/** 「不该弹」的用例：等异步查询都落定后再断言 */
const settle = () =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
  });

describe("WhatsNewNotice", () => {
  beforeEach(() => {
    mocks.version = "4.0.4";
    mocks.settings = {
      onboardingTourSeen: true,
      setupTourSeen: true,
      newLayoutNoticeConfirmed: true,
      whatsNewSeenVersion: "4.0.1",
    };
    mocks.entries = [
      entry("4.1.0", "未来版本"),
      entry("4.0.4", "第四版甲", "第四版乙"),
      entry("4.0.3"),
      entry("4.0.2", "第二版"),
      entry("4.0.1", "第一版"),
    ];
    mocks.save.mockReset().mockResolvedValue(true);
    mocks.openExternal.mockReset().mockResolvedValue(undefined);
    mocks.getAll.mockReset().mockResolvedValue({ p1: { id: "p1" } });
  });

  it("lists every version since the last one seen and records the current version", async () => {
    renderNotice();
    expect(await screen.findByText("whatsNew.updatedTo")).toBeInTheDocument();
    expect(screen.getByText("whatsNew.since")).toBeInTheDocument();
    expect(screen.getByText("v4.0.4")).toBeInTheDocument();
    expect(screen.getByText("第四版乙")).toBeInTheDocument();
    expect(screen.getByText("v4.0.2")).toBeInTheDocument();
    expect(screen.queryByText("v4.0.1")).not.toBeInTheDocument();
    expect(screen.queryByText("v4.0.3")).not.toBeInTheDocument();
    expect(screen.queryByText("v4.1.0")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "whatsNew.confirm" }));
    await waitFor(() => expect(title()).not.toBeInTheDocument());
    expect(mocks.save).toHaveBeenCalledWith(
      expect.objectContaining({ whatsNewSeenVersion: "4.0.4" }),
    );
  });

  it("shows only the current version when nothing was recorded before", async () => {
    mocks.settings = {
      onboardingTourSeen: true,
      setupTourSeen: true,
      newLayoutNoticeConfirmed: true,
    };
    renderNotice();
    expect(await screen.findByText("v4.0.4")).toBeInTheDocument();
    expect(screen.queryByText("v4.0.2")).not.toBeInTheDocument();
    expect(screen.queryByText("whatsNew.since")).not.toBeInTheDocument();
  });

  it("stays closed when the current version was already seen", async () => {
    mocks.settings!.whatsNewSeenVersion = "4.0.4";
    renderNotice();
    await settle();
    expect(title()).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
  });

  it("stays closed after a downgrade and keeps the higher version", async () => {
    mocks.version = "4.0.2";
    mocks.settings!.whatsNewSeenVersion = "4.0.4";
    renderNotice();
    await settle();
    expect(title()).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
  });

  it("silently records the version when there is nothing to show", async () => {
    mocks.version = "4.0.3";
    mocks.settings!.whatsNewSeenVersion = "4.0.2";
    renderNotice();
    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({ whatsNewSeenVersion: "4.0.3" }),
      ),
    );
    expect(title()).not.toBeInTheDocument();
  });

  it("waits for the welcome dialog on a fresh install", async () => {
    mocks.settings = { onboardingTourSeen: undefined };
    renderNotice();
    await settle();
    expect(title()).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
  });

  it("stays hidden for the rest of a first-run session, even if the tutorial did not record a version", async () => {
    mocks.settings = { onboardingTourSeen: undefined };
    const view = renderNotice();
    await settle();

    // 教程确认了，但当时没读到版本，whatsNewSeenVersion 还是空的
    mocks.settings = {
      onboardingTourSeen: true,
      setupTourSeen: true,
      newLayoutNoticeConfirmed: true,
    };
    view.rerender(
      <QueryClientProvider client={createTestQueryClient()}>
        <WhatsNewNotice />
      </QueryClientProvider>,
    );
    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({ whatsNewSeenVersion: "4.0.4" }),
      ),
    );
    expect(title()).not.toBeInTheDocument();
  });

  it("shows after the tour for users already on 4.x", async () => {
    // 看过旧教程的老用户：新教程没看完之前，摘要等着
    mocks.settings = {
      onboardingTourSeen: true,
      newLayoutNoticeConfirmed: true,
      whatsNewSeenVersion: "4.0.1",
    };
    const view = renderNotice();
    await settle();
    expect(title()).not.toBeInTheDocument();

    // 教程结束：只写了教程的标记，更新摘要的版本留着
    mocks.settings = {
      ...mocks.settings,
      onboardingTourSeen: true,
      setupTourSeen: true,
    };
    view.rerender(
      <QueryClientProvider client={createTestQueryClient()}>
        <WhatsNewNotice />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("whatsNew.updatedTo")).toBeInTheDocument();
    expect(screen.getByText("v4.0.4")).toBeInTheDocument();
  });

  it("waits while the new layout dialog is showing", async () => {
    mocks.settings = {
      onboardingTourSeen: true,
      setupTourSeen: true,
      whatsNewSeenVersion: "4.0.1",
    };
    renderNotice();
    await waitFor(() => expect(mocks.getAll).toHaveBeenCalled());
    await settle();
    expect(title()).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
  });

  it("shows when the new layout dialog does not apply", async () => {
    mocks.settings = {
      onboardingTourSeen: true,
      setupTourSeen: true,
      whatsNewSeenVersion: "4.0.1",
    };
    mocks.getAll.mockResolvedValue({});
    renderNotice();
    expect(await screen.findByText("whatsNew.updatedTo")).toBeInTheDocument();
  });

  it("collapses older versions and opens the changelog list", async () => {
    mocks.settings!.whatsNewSeenVersion = "4.0.0";
    mocks.entries = [
      entry("4.0.4", "第四版"),
      entry("4.0.3", "第三版"),
      entry("4.0.2", "第二版"),
      entry("4.0.1", "第一版"),
    ];
    renderNotice();
    await screen.findByText("v4.0.4");
    expect(screen.queryByText("v4.0.1")).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "whatsNew.showEarlier" }),
    );
    expect(screen.getByText("v4.0.1")).toBeInTheDocument();

    fireEvent.click(
      screen.getAllByRole("button", { name: "whatsNew.versionDetails" })[0],
    );
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://ccswitch.io/zh/changelog/4.0.4",
    );

    fireEvent.click(screen.getByRole("button", { name: "whatsNew.viewFull" }));
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://ccswitch.io/zh/changelog",
    );
    await waitFor(() => expect(title()).not.toBeInTheDocument());
    expect(mocks.save).toHaveBeenCalledWith(
      expect.objectContaining({ whatsNewSeenVersion: "4.0.4" }),
    );
  });

  describe("annual report shortcut", () => {
    const shortcut = () =>
      screen.queryByRole("button", { name: "usage.annualReport.entryButton" });

    beforeEach(() => {
      // 入口按日期下线，固定系统时间；只换 Date，别的定时器照常走
      vi.useFakeTimers({ toFake: ["Date"] });
      vi.setSystemTime(new Date(2027, 0, 31, 23, 59));
      mocks.version = "4.0.68";
      mocks.settings!.whatsNewSeenVersion = "4.0.66";
      mocks.entries = [
        entry("4.0.68", "后一版"),
        entry("4.0.67", "年度报告"),
        entry("4.0.66", "前一版"),
      ];
    });

    afterEach(() => {
      vi.useRealTimers();
      localStorage.clear();
    });

    it("opens the annual report and closes the summary", async () => {
      renderNotice();
      await screen.findByText("v4.0.67");
      expect(screen.queryByTestId("annual-report-modal")).toBeNull();

      fireEvent.click(shortcut()!);
      expect(screen.getByTestId("annual-report-modal")).toBeInTheDocument();
      await waitFor(() => expect(title()).not.toBeInTheDocument());
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({ whatsNewSeenVersion: "4.0.68" }),
      );
      // 摘要关掉、设置刷新之后，年度报告还开着
      expect(screen.getByTestId("annual-report-modal")).toBeInTheDocument();
    });

    it("still shows after the release that introduced it has been seen", async () => {
      mocks.settings!.whatsNewSeenVersion = "4.0.67";
      renderNotice();
      await screen.findByText("v4.0.68");
      expect(screen.queryByText("v4.0.67")).not.toBeInTheDocument();
      expect(shortcut()).toBeInTheDocument();
    });

    it("shows a single shortcut above the versions when several are listed", async () => {
      renderNotice();
      const newest = await screen.findByText("v4.0.68");
      expect(screen.getByText("v4.0.67")).toBeInTheDocument();
      // queryByRole 匹配到多个会直接抛错，所以这里同时验证了只有一个
      const button = shortcut()!;
      expect(
        button.compareDocumentPosition(newest) &
          Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
    });

    it("is gone from February 2027", async () => {
      vi.setSystemTime(new Date(2027, 1, 1));
      renderNotice();
      await screen.findByText("v4.0.67");
      expect(shortcut()).toBeNull();
    });

    it("can be dismissed for good without closing the summary", async () => {
      const first = renderNotice();
      await screen.findByText("v4.0.68");
      fireEvent.click(screen.getByRole("button", { name: "common.close" }));
      expect(shortcut()).toBeNull();
      expect(screen.queryByRole("button", { name: "common.close" })).toBeNull();
      expect(title()).toBeInTheDocument();
      expect(screen.queryByTestId("annual-report-modal")).toBeNull();
      expect(mocks.save).not.toHaveBeenCalled();
      first.unmount();

      renderNotice();
      await screen.findByText("v4.0.68");
      expect(shortcut()).toBeNull();
    });

    it("stays away once the report has been opened", async () => {
      hideAnnualReportShortcut();
      renderNotice();
      await screen.findByText("v4.0.68");
      expect(shortcut()).toBeNull();
    });

    it("is hidden when usage is turned off", async () => {
      mocks.settings!.disabledFeatures = ["usage"];
      renderNotice();
      await screen.findByText("v4.0.67");
      expect(shortcut()).toBeNull();
    });
  });
});
