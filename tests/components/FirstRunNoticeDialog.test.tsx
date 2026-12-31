import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  save: vi.fn(),
  completeInitialSetup: vi.fn(),
  setAppManaged: vi.fn(),
  setFeatureEnabled: vi.fn(),
  getAppsInUse: vi.fn(),
  settings: undefined as
    | {
        firstRunNoticeConfirmed?: boolean;
        newLayoutNoticeConfirmed?: boolean;
        onboardingTourSeen?: boolean;
        setupTourSeen?: boolean;
        managedApps?: string[];
        visibleApps?: Record<string, boolean>;
        whatsNewSeenVersion?: string;
        disabledFeatures?: string[];
      }
    | undefined,
}));

vi.mock("@/lib/api", () => ({
  settingsApi: {
    save: mocks.save,
    completeInitialSetup: mocks.completeInitialSetup,
    setAppManaged: mocks.setAppManaged,
    setFeatureEnabled: mocks.setFeatureEnabled,
    getAppsInUse: mocks.getAppsInUse,
  },
}));
vi.mock("@/lib/query", () => ({
  useSettingsQuery: () => ({ data: mocks.settings }),
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: async () => "4.0.25",
}));

import { FirstRunNoticeDialog } from "@/components/FirstRunNoticeDialog";
import { APP_IDS } from "@/config/appSpecs";
import { OnboardingTour, TOUR_STEPS } from "@/components/OnboardingTour";
import { WindowControlsContext } from "@/components/shell/AppPageHeader";
import { startOnboardingTour } from "@/lib/onboardingTour";

function withClient(ui: React.ReactNode) {
  const client = createTestQueryClient();
  return <QueryClientProvider client={client}>{ui}</QueryClientProvider>;
}

const next = () =>
  fireEvent.click(screen.getByRole("button", { name: "tutorial.next" }));

const addAnchor = (
  id: string,
  rect: Partial<DOMRect>,
  parent: HTMLElement = document.body,
) => {
  const el = document.createElement("div");
  el.setAttribute("data-tour", id);
  el.getBoundingClientRect = () =>
    ({
      top: 0,
      left: 0,
      right: 0,
      bottom: 0,
      width: 0,
      height: 0,
      ...rect,
    }) as DOMRect;
  parent.appendChild(el);
  return el;
};

describe("FirstRunNoticeDialog", () => {
  beforeEach(() => {
    mocks.settings = { onboardingTourSeen: undefined };
    mocks.save.mockReset().mockResolvedValue(true);
    mocks.completeInitialSetup.mockReset().mockResolvedValue(true);
    mocks.setAppManaged
      .mockReset()
      .mockResolvedValue({ changed: true, exitedRouteMode: false });
    mocks.setFeatureEnabled.mockReset().mockResolvedValue(true);
    mocks.getAppsInUse.mockReset().mockResolvedValue([]);
    // 检测已经有结果：全新安装跳过教程要等它
    localStorage.setItem(
      "cc-switch-cache:installed-apps",
      JSON.stringify(Object.fromEntries(APP_IDS.map((id) => [id, false]))),
    );
  });

  afterEach(() => {
    localStorage.removeItem("cc-switch-cache:installed-apps");
  });

  it("walks through the tour and records it once finished", async () => {
    mocks.settings = { managedApps: ["claude"] };
    const onBeforeOpen = vi.fn();
    const onNavigatePage = vi.fn();
    render(
      withClient(
        <FirstRunNoticeDialog
          onBeforeOpen={onBeforeOpen}
          onNavigatePage={onNavigatePage}
        />,
      ),
    );
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
    // 启动时可能停在上次的页面（比如设置）：弹出时先回到供应商页，只切这一次
    expect(onBeforeOpen).toHaveBeenCalledTimes(1);
    expect(onNavigatePage).not.toHaveBeenCalled();

    // 第一步没有「上一步」，「跳过」统一放在小窗右上角
    expect(
      screen.queryByRole("button", { name: "tutorial.back" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getAllByRole("button", { name: "tutorial.skip" }),
    ).toHaveLength(1);

    for (const step of TOUR_STEPS.slice(1)) {
      next();
      expect(
        screen.getByText(step.choice?.titleKey ?? step.titleKey),
      ).toBeInTheDocument();
    }

    expect(onNavigatePage.mock.calls.map((c) => c[0])).toEqual([
      "apps",
      "usage",
      "auth",
      "providers",
    ]);
    expect(onBeforeOpen).toHaveBeenCalledTimes(1);

    // 最后一步没有「下一步」和「跳过」，按钮换成「保存并开始使用」
    expect(
      screen.queryByRole("button", { name: "tutorial.next" }),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "tutorial.skip" }),
    ).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByRole("button", { name: "tutorial.setup.finish" }),
    );
    await waitFor(() =>
      expect(screen.queryByText("tutorial.more.title")).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(mocks.save).toHaveBeenCalled());
    // 教程讲的就是当前版本，「界面改版了」和更新摘要一并记成已看
    expect(mocks.save).toHaveBeenCalledTimes(1);
    expect(mocks.save).toHaveBeenCalledWith(
      expect.objectContaining({
        onboardingTourSeen: true,
        setupTourSeen: true,
        firstRunNoticeConfirmed: true,
        newLayoutNoticeConfirmed: true,
        whatsNewSeenVersion: "4.0.25",
      }),
    );
  });

  it("records the tour as seen when skipped", async () => {
    render(withClient(<FirstRunNoticeDialog />));
    fireEvent.click(screen.getByRole("button", { name: "tutorial.skip" }));
    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({ onboardingTourSeen: true }),
      ),
    );
    expect(screen.queryByText("firstRunNotice.title")).not.toBeInTheDocument();
  });

  it("leaves the update summary for 4.x users to see after the tour", async () => {
    mocks.settings = {
      firstRunNoticeConfirmed: true,
      newLayoutNoticeConfirmed: true,
      whatsNewSeenVersion: "4.0.20",
    };
    render(withClient(<FirstRunNoticeDialog />));
    fireEvent.click(screen.getByRole("button", { name: "tutorial.skip" }));
    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(1));
    expect(mocks.save).toHaveBeenCalledWith(
      expect.objectContaining({
        onboardingTourSeen: true,
        whatsNewSeenVersion: "4.0.20",
      }),
    );
  });

  it("records the update summary as seen for 3.x upgraders", async () => {
    mocks.settings = { firstRunNoticeConfirmed: true };
    render(withClient(<FirstRunNoticeDialog />));
    fireEvent.click(screen.getByRole("button", { name: "tutorial.skip" }));
    await waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({
          newLayoutNoticeConfirmed: true,
          whatsNewSeenVersion: "4.0.25",
        }),
      ),
    );
  });

  it("records the tour as seen when dismissed with Escape", async () => {
    render(withClient(<FirstRunNoticeDialog />));
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    await waitFor(() => expect(mocks.save).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("goes back a step", () => {
    render(withClient(<FirstRunNoticeDialog />));
    next();
    fireEvent.click(screen.getByRole("button", { name: "tutorial.back" }));
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
  });

  it("moves between steps with the arrow keys", () => {
    render(withClient(<FirstRunNoticeDialog />));
    const dialog = screen.getByRole("dialog");
    fireEvent.keyDown(dialog, { key: "ArrowRight" });
    expect(screen.getByText("tutorial.setup.appsTitle")).toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "ArrowLeft" });
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
  });

  it("shows once to users who dismissed the old welcome dialog", () => {
    mocks.settings = { firstRunNoticeConfirmed: true };
    render(withClient(<FirstRunNoticeDialog />));
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
  });

  it("shows once more to users who saw the tour before it had choices", () => {
    mocks.settings = { onboardingTourSeen: true };
    render(withClient(<FirstRunNoticeDialog />));
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
    // 和新用户一样在教程里选
    next();
    expect(screen.getByText("tutorial.setup.appsTitle")).toBeInTheDocument();
  });

  it("stays hidden once the tour was seen", () => {
    mocks.settings = {
      firstRunNoticeConfirmed: true,
      onboardingTourSeen: true,
      setupTourSeen: true,
    };
    render(withClient(<FirstRunNoticeDialog />));
    expect(screen.queryByText("firstRunNotice.title")).not.toBeInTheDocument();
  });

  it("stays hidden until settings load", () => {
    mocks.settings = undefined;
    render(withClient(<FirstRunNoticeDialog />));
    expect(screen.queryByText("firstRunNotice.title")).not.toBeInTheDocument();
  });

  it("replays on request without touching settings", async () => {
    mocks.settings = { onboardingTourSeen: true, setupTourSeen: true };
    const onBeforeOpen = vi.fn();
    render(withClient(<FirstRunNoticeDialog onBeforeOpen={onBeforeOpen} />));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    // 教程不弹就不动页面
    expect(onBeforeOpen).not.toHaveBeenCalled();

    act(() => startOnboardingTour());
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
    expect(onBeforeOpen).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "tutorial.skip" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
  });
});

describe("OnboardingTour", () => {
  afterEach(() => {
    document.querySelectorAll("[data-tour]").forEach((el) => el.remove());
  });

  const spotlights = () => screen.queryAllByTestId("tour-spotlight");
  const spotlight = () => {
    const list = spotlights();
    expect(list.length).toBeGreaterThan(0);
    return list[0];
  };

  it("restarts from the first step when reopened", () => {
    const onClose = vi.fn();
    const { rerender } = render(<OnboardingTour open onClose={onClose} />);
    next();
    expect(screen.getByText(TOUR_STEPS[1].titleKey)).toBeInTheDocument();

    rerender(<OnboardingTour open={false} onClose={onClose} />);
    rerender(<OnboardingTour open onClose={onClose} />);
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
  });

  it("cuts the spotlight out around the anchored element", () => {
    const anchor = document.createElement("div");
    anchor.setAttribute("data-tour", "apps");
    anchor.getBoundingClientRect = () =>
      ({
        top: 50,
        left: 10,
        right: 210,
        bottom: 250,
        width: 200,
        height: 200,
      }) as DOMRect;
    document.body.appendChild(anchor);

    render(<OnboardingTour open onClose={vi.fn()} />);
    // 欢迎页没有要圈的元素：不渲染亮框
    expect(spotlights()).toHaveLength(0);

    next();
    expect(screen.getByText("tutorial.apps.title")).toBeInTheDocument();
    // 四周各外扩 6px
    expect(spotlight().style.top).toBe("44px");
    expect(spotlight().style.left).toBe("4px");
    expect(spotlight().style.width).toBe("212px");
    expect(spotlight().style.height).toBe("212px");
  });

  const goTo = (stepId: string) => {
    const target = TOUR_STEPS.findIndex((step) => step.id === stepId);
    for (let i = 0; i < target; i++) next();
  };

  it("drops the previous highlight when the next step has nothing to point at", () => {
    // 加供应商按钮在、模式切换不在（如 OpenCode）：模式那一步不能还圈着按钮
    addAnchor("add-provider", {
      top: 10,
      left: 600,
      right: 700,
      bottom: 40,
      width: 100,
      height: 30,
    });
    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("add");
    expect(spotlight().style.width).toBe("112px");

    next();
    expect(screen.getByText("tutorial.modes.title")).toBeInTheDocument();
    expect(spotlights()).toHaveLength(0);
    expect(screen.getByText("tutorial.modes.unavailable")).toBeInTheDocument();
  });

  it("opens on the centered welcome step after closing on a highlighted one", () => {
    addAnchor("nav-settings", {
      top: 400,
      left: 10,
      right: 100,
      bottom: 430,
      width: 90,
      height: 30,
    });
    const onClose = vi.fn();
    const { rerender } = render(<OnboardingTour open onClose={onClose} />);
    goTo("more");
    expect(spotlights()).toHaveLength(1);

    rerender(<OnboardingTour open={false} onClose={onClose} />);
    rerender(<OnboardingTour open onClose={onClose} />);
    expect(screen.getByText("firstRunNotice.title")).toBeInTheDocument();
    expect(spotlights()).toHaveLength(0);
  });

  it("points at the first provider card, or the empty list on a fresh install", () => {
    const empty = addAnchor("provider-empty", {
      top: 100,
      left: 220,
      right: 800,
      bottom: 400,
      width: 580,
      height: 300,
    });
    const { unmount } = render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("providers");
    expect(screen.getByText("tutorial.providers.empty")).toBeInTheDocument();
    expect(
      screen.queryByText("tutorial.providers.body"),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText("firstRunNotice.bodyOfficial"),
    ).not.toBeInTheDocument();
    expect(spotlight().style.top).toBe("94px");
    unmount();
    empty.remove();

    addAnchor("provider-card", {
      top: 120,
      left: 220,
      right: 800,
      bottom: 180,
      width: 580,
      height: 60,
    });
    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("providers");
    expect(screen.getByText("tutorial.providers.body")).toBeInTheDocument();
    expect(screen.getByText("firstRunNotice.bodyOfficial")).toBeInTheDocument();
    expect(
      screen.queryByText("tutorial.providers.empty"),
    ).not.toBeInTheDocument();
    expect(spotlight().style.top).toBe("114px");
  });

  it("highlights the mode switch when the app has one", () => {
    addAnchor("mode-tabs", {
      top: 60,
      left: 220,
      right: 420,
      bottom: 96,
      width: 200,
      height: 36,
    });
    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("modes");
    expect(spotlight().style.width).toBe("212px");
    expect(screen.getByText("tutorial.modes.directTitle")).toBeInTheDocument();
    expect(screen.getByText("tutorial.modes.routeTitle")).toBeInTheDocument();
    expect(screen.getByText("tutorial.modes.stackTitle")).toBeInTheDocument();
    expect(
      screen.queryByText("tutorial.modes.unavailable"),
    ).not.toBeInTheDocument();
  });

  it("falls back to a centered card when the anchor is missing", () => {
    render(<OnboardingTour open onClose={vi.fn()} />);
    next();
    expect(screen.getByText("tutorial.apps.title")).toBeInTheDocument();
    expect(spotlights()).toHaveLength(0);
  });

  it("allows skipping via the header skip button on any step", () => {
    const onClose = vi.fn();
    render(<OnboardingTour open onClose={onClose} />);
    goTo("add");
    fireEvent.click(screen.getByRole("button", { name: "tutorial.skip" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("skips the steps about features that are turned off", () => {
    const onNavigatePage = vi.fn();
    render(
      <OnboardingTour
        open
        onClose={vi.fn()}
        onNavigatePage={onNavigatePage}
        disabledFeatures={["usage", "mcp"]}
      />,
    );
    // 用量统计那一步没了；「共用功能」那一步还有别的功能可讲，留着
    const dots = screen.getByRole("group").querySelectorAll("button");
    expect(dots).toHaveLength(TOUR_STEPS.length - 1);
    for (let i = 1; i < dots.length; i++) next();
    expect(screen.queryByText("tutorial.usage.title")).not.toBeInTheDocument();
    expect(onNavigatePage).not.toHaveBeenCalledWith("usage");
    expect(onNavigatePage).toHaveBeenCalledWith("auth");
  });

  it("skips the auth center step when it is turned off", () => {
    const onNavigatePage = vi.fn();
    render(
      <OnboardingTour
        open
        onClose={vi.fn()}
        onNavigatePage={onNavigatePage}
        disabledFeatures={["auth"]}
      />,
    );
    const dots = screen.getByRole("group").querySelectorAll("button");
    expect(dots).toHaveLength(TOUR_STEPS.length - 1);
    for (let i = 1; i < dots.length; i++) next();
    expect(onNavigatePage).not.toHaveBeenCalledWith("auth");
  });

  it("leaves out the connection modes that are turned off", () => {
    const goToModes = () => {
      const index = TOUR_STEPS.findIndex((step) => step.id === "modes");
      fireEvent.click(
        screen.getByRole("group").querySelectorAll("button")[index],
      );
    };
    const { rerender } = render(
      <OnboardingTour open onClose={vi.fn()} disabledFeatures={["stack"]} />,
    );
    goToModes();
    expect(screen.getByText("mode.tabsLabel")).toBeInTheDocument();
    expect(screen.getByText("tutorial.modes.routeTitle")).toBeInTheDocument();
    expect(
      screen.queryByText("tutorial.modes.stackTitle"),
    ).not.toBeInTheDocument();

    // 路由关着就只剩直连，这一步没什么可讲
    rerender(
      <OnboardingTour open onClose={vi.fn()} disabledFeatures={["routing"]} />,
    );
    expect(screen.getByRole("group").querySelectorAll("button")).toHaveLength(
      TOUR_STEPS.length - 1,
    );
  });

  it("jumps directly to a step when clicking progress dots", () => {
    render(<OnboardingTour open onClose={vi.fn()} />);
    const dots = screen.getByRole("group").querySelectorAll("button");
    expect(dots).toHaveLength(TOUR_STEPS.length);
    fireEvent.click(dots[3]);
    expect(screen.getByText(TOUR_STEPS[3].titleKey)).toBeInTheDocument();
  });

  it("highlights Settings on the last step", () => {
    addAnchor("nav-settings", {
      top: 470,
      left: 102,
      right: 192,
      bottom: 498,
      width: 90,
      height: 28,
    });

    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("more");
    const list = spotlights();
    expect(list).toHaveLength(1);
    expect(list[0].style.left).toBe("96px");
    expect(list[0].style.width).toBe("102px");
  });

  it("navigates across apps, usage, and auth steps and returns to providers on back or close", () => {
    const onNavigatePage = vi.fn();
    const onClose = vi.fn();
    addAnchor("apps-row", {
      top: 100,
      left: 224,
      right: 960,
      bottom: 160,
      width: 736,
      height: 60,
    });
    addAnchor("apps-actions", {
      top: 10,
      left: 780,
      right: 980,
      bottom: 42,
      width: 200,
      height: 32,
    });
    addAnchor("usage-filters", {
      top: 56,
      left: 224,
      right: 960,
      bottom: 96,
      width: 736,
      height: 40,
    });
    addAnchor("usage-actions", {
      top: 10,
      left: 800,
      right: 980,
      bottom: 42,
      width: 180,
      height: 32,
    });
    addAnchor("auth-toggles", {
      top: 68,
      left: 224,
      right: 960,
      bottom: 180,
      width: 736,
      height: 112,
    });
    addAnchor("auth-refresh", {
      top: 10,
      left: 860,
      right: 980,
      bottom: 42,
      width: 120,
      height: 32,
    });

    const { rerender } = render(
      <OnboardingTour open onClose={onClose} onNavigatePage={onNavigatePage} />,
    );
    expect(onNavigatePage).not.toHaveBeenCalled();

    goTo("appsPage");
    expect(onNavigatePage).toHaveBeenLastCalledWith("apps");
    expect(spotlights()).toHaveLength(2);

    // 从「应用」页那一步退回上一步时切回供应商页
    fireEvent.click(screen.getByRole("button", { name: "tutorial.back" }));
    expect(onNavigatePage).toHaveBeenLastCalledWith("providers");

    next();
    expect(onNavigatePage).toHaveBeenLastCalledWith("apps");
    next();
    expect(onNavigatePage).toHaveBeenLastCalledWith("usage");
    expect(spotlights()).toHaveLength(2);

    next();
    expect(onNavigatePage).toHaveBeenLastCalledWith("auth");
    expect(spotlights()).toHaveLength(2);

    // 在授权中心步骤直接关闭时也切回供应商页
    rerender(
      <OnboardingTour
        open={false}
        onClose={onClose}
        onNavigatePage={onNavigatePage}
      />,
    );
    expect(onNavigatePage).toHaveBeenLastCalledWith("providers");
  });

  it("clips overflowing anchors to their scrollable ancestor bounds", () => {
    const scroller = document.createElement("div");
    scroller.style.overflowY = "auto";
    scroller.getBoundingClientRect = () =>
      ({
        top: 44,
        left: 0,
        right: 200,
        bottom: 300,
        width: 200,
        height: 256,
      }) as DOMRect;
    document.body.appendChild(scroller);

    addAnchor(
      "apps",
      {
        top: 44,
        left: 8,
        right: 192,
        bottom: 480,
        width: 184,
        height: 436,
      },
      scroller,
    );

    render(<OnboardingTour open onClose={vi.fn()} />);
    next();
    expect(spotlight().style.top).toBe("38px");
    expect(spotlight().style.height).toBe("268px");
    scroller.remove();
  });

  it("includes nav-plugins in the shared sidebar spotlight group", () => {
    addAnchor("nav-mcp", {
      top: 260,
      left: 8,
      right: 192,
      bottom: 288,
      width: 184,
      height: 28,
    });
    addAnchor("nav-skills", {
      top: 288,
      left: 8,
      right: 192,
      bottom: 316,
      width: 184,
      height: 28,
    });
    addAnchor("nav-plugins", {
      top: 316,
      left: 8,
      right: 192,
      bottom: 344,
      width: 184,
      height: 28,
    });
    addAnchor("nav-prompts", {
      top: 344,
      left: 8,
      right: 192,
      bottom: 372,
      width: 184,
      height: 28,
    });
    addAnchor("nav-sessions", {
      top: 372,
      left: 8,
      right: 192,
      bottom: 400,
      width: 184,
      height: 28,
    });

    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("shared");
    const box = spotlight();
    expect(box.style.top).toBe("254px");
    expect(box.style.height).toBe("152px");
  });

  it("renders ModalDragStrip window controls in the overlay outside the dialog card", () => {
    render(
      <WindowControlsContext.Provider
        value={<button type="button">WindowClose</button>}
      >
        <OnboardingTour open onClose={vi.fn()} />
      </WindowControlsContext.Provider>,
    );
    const closeWin = screen.getByRole("button", { name: "WindowClose" });
    const overlay = screen.getByTestId("onboarding-tour");
    const dialog = screen.getByRole("dialog");
    expect(overlay).toContainElement(closeWin);
    expect(dialog).not.toContainElement(closeWin);
  });

  it("handles navigation keys globally and blocks Ctrl+F, Ctrl+, and Ctrl+\\ while open", () => {
    const onClose = vi.fn();
    render(<OnboardingTour open onClose={onClose} />);

    fireEvent.keyDown(document.body, { key: "ArrowRight" });
    expect(screen.getByText(TOUR_STEPS[1].titleKey)).toBeInTheDocument();

    fireEvent.keyDown(document.body, { key: "ArrowLeft" });
    expect(screen.getByText(TOUR_STEPS[0].titleKey)).toBeInTheDocument();

    for (const key of ["f", ",", "\\"]) {
      const blocked = new KeyboardEvent("keydown", {
        key,
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
      window.dispatchEvent(blocked);
      expect(blocked.defaultPrevented).toBe(true);
    }

    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("highlights both the app list and the bottom Apps button on the apps step", () => {
    addAnchor("apps", {
      top: 50,
      left: 8,
      right: 192,
      bottom: 250,
      width: 184,
      height: 200,
    });
    addAnchor("nav-apps", {
      top: 520,
      left: 8,
      right: 100,
      bottom: 548,
      width: 92,
      height: 28,
    });

    render(<OnboardingTour open onClose={vi.fn()} />);
    next();
    const list = spotlights();
    expect(list).toHaveLength(2);
    expect(list[0].style.top).toBe("44px");
    expect(list[1].style.top).toBe("514px");

    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveAttribute("aria-describedby");
    expect(
      document.getElementById(dialog.getAttribute("aria-describedby")!),
    ).toHaveTextContent("tutorial.apps.body");
  });

  it("keeps Tab trapped and Escape working after clicking the backdrop or dialog card", () => {
    const onClose = vi.fn();
    render(
      <>
        <button type="button">OutsideAction</button>
        <OnboardingTour open onClose={onClose} />
      </>,
    );

    const outside = screen.getByRole("button", { name: "OutsideAction" });
    const dialog = screen.getByRole("dialog");
    const backdrop = screen.getByTestId("tour-backdrop");
    const primary = screen.getByRole("button", { name: "tutorial.next" });

    expect(primary).toHaveFocus();

    const mouseDown = new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
    });
    backdrop.dispatchEvent(mouseDown);
    expect(mouseDown.defaultPrevented).toBe(true);
    fireEvent.click(backdrop);
    expect(primary).toHaveFocus();

    fireEvent.keyDown(document.body, { key: "Tab" });
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
    expect(outside).not.toHaveFocus();

    // 即使点击卡片非按钮区域使焦点落到卡片容器或 body，Tab 仍会回到卡片按钮内，Esc 仍能关闭
    dialog.focus();
    expect(dialog).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(Array.from(dialog.querySelectorAll("button"))).toContain(
      document.activeElement,
    );

    fireEvent.keyDown(document.body, { key: "Tab", shiftKey: true });
    expect(Array.from(dialog.querySelectorAll("button"))).toContain(
      document.activeElement,
    );

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps the card still while the sidebar changes under the choices", async () => {
    const list = addAnchor("nav-mcp", {
      top: 300,
      left: 8,
      right: 192,
      bottom: 400,
      width: 184,
      height: 100,
    });
    render(
      <OnboardingTour
        open
        onClose={vi.fn()}
        setup={{
          appsContent: null,
          featuresContent: null,
          modesContent: null,
          canConfirmApps: true,
          confirmed: ["apps"],
          onConfirm: vi.fn(),
          importsOnFinish: false,
          onFinish: vi.fn(),
        }}
      />,
    );
    next();
    next();
    expect(spotlights()).toHaveLength(1);
    const { top, left } = screen.getByRole("dialog").style;
    // 功能全关掉，侧栏里要圈的入口都没了
    list.remove();
    await waitFor(() => expect(spotlights()).toHaveLength(0));
    expect(screen.getByRole("dialog").style.top).toBe(top);
    expect(screen.getByRole("dialog").style.left).toBe(left);
  });

  it("puts each step straight in place instead of sliding the card there", async () => {
    addAnchor("add-provider", {
      top: 10,
      left: 600,
      right: 700,
      bottom: 40,
      width: 100,
      height: 30,
    });
    render(<OnboardingTour open onClose={vi.fn()} />);
    const card = screen.getByRole("dialog");
    // 宽高是瞬间变的，位置带过渡就会看着像抖动
    expect(card.className).not.toMatch(/transition/);
    goTo("add");
    const { top, left } = card.style;
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect([card.style.top, card.style.left]).toEqual([top, left]);
  });

  it("keeps the card out of sight until the page of the step is there", async () => {
    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("appsPage");
    const card = screen.getByRole("dialog");
    expect(card).toHaveClass("opacity-0");

    addAnchor("apps-row", {
      top: 100,
      left: 220,
      right: 800,
      bottom: 160,
      width: 580,
      height: 60,
    });
    await waitFor(() => expect(spotlights()).toHaveLength(1));
    expect(card).not.toHaveClass("opacity-0");
  });

  it("shows the card anyway when the page never offers anything to point at", async () => {
    render(<OnboardingTour open onClose={vi.fn()} />);
    goTo("usage");
    const card = screen.getByRole("dialog");
    expect(card).toHaveClass("opacity-0");
    await waitFor(() => expect(card).not.toHaveClass("opacity-0"));
  });

  it("snaps centered card coordinates to whole pixels on odd viewports", () => {
    const prevWidth = window.innerWidth;
    const prevHeight = window.innerHeight;
    Object.defineProperty(window, "innerWidth", {
      configurable: true,
      value: 1001,
    });
    Object.defineProperty(window, "innerHeight", {
      configurable: true,
      value: 701,
    });
    try {
      render(<OnboardingTour open onClose={vi.fn()} />);
      const dialog = screen.getByRole("dialog");
      expect(dialog.style.left).toBe("321px");
      expect(dialog.style.top).toBe("241px");
    } finally {
      Object.defineProperty(window, "innerWidth", {
        configurable: true,
        value: prevWidth,
      });
      Object.defineProperty(window, "innerHeight", {
        configurable: true,
        value: prevHeight,
      });
    }
  });
});

describe("FirstRunNoticeDialog initial setup", () => {
  beforeEach(() => {
    mocks.settings = { onboardingTourSeen: undefined };
    mocks.save.mockReset().mockResolvedValue(true);
    mocks.completeInitialSetup.mockReset().mockResolvedValue(true);
    mocks.setAppManaged
      .mockReset()
      .mockResolvedValue({ changed: true, exitedRouteMode: false });
    mocks.setFeatureEnabled.mockReset().mockResolvedValue(true);
    mocks.getAppsInUse.mockReset().mockResolvedValue([]);
    // 本机「检测到」Claude Code 和 Codex（应用页共用的安装状态缓存）
    localStorage.setItem(
      "cc-switch-cache:installed-apps",
      JSON.stringify(
        Object.fromEntries(
          APP_IDS.map((app) => [app, app === "claude" || app === "codex"]),
        ),
      ),
    );
  });

  afterEach(() => {
    localStorage.removeItem("cc-switch-cache:installed-apps");
    document.querySelectorAll("[data-tour]").forEach((el) => el.remove());
  });

  const goToAppChoices = async (
    props: React.ComponentProps<typeof FirstRunNoticeDialog> = {},
  ) => {
    render(withClient(<FirstRunNoticeDialog {...props} />));
    next();
    // 「应用」一步带上勾选
    await screen.findByText("tutorial.setup.appsTitle");
    // 默认勾选要等「正在用的应用」读回来
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "tutorial.next" }),
      ).toBeEnabled(),
    );
  };
  const goToFeatureChoices = async (
    props?: React.ComponentProps<typeof FirstRunNoticeDialog>,
  ) => {
    await goToAppChoices(props);
    next();
    expect(
      screen.getByText("tutorial.setup.featuresTitle"),
    ).toBeInTheDocument();
  };
  const app = (name: RegExp) => screen.getByRole("checkbox", { name });
  const routing = () => app(/^mode\.names\.route/);
  const stack = () => app(/^mode\.names\.stack/);
  const dots = () =>
    screen.getAllByRole("button", { name: "tutorial.progress" });
  const click = (name: string) =>
    fireEvent.click(screen.getByRole("button", { name }));
  const goToModeChoices = () => {
    next();
    next();
    next();
    expect(screen.getByText("tutorial.modes.title")).toBeInTheDocument();
  };
  const goToEnd = () => {
    fireEvent.click(dots().at(-1)!);
    expect(screen.getByText("tutorial.more.title")).toBeInTheDocument();
  };
  const finished = () =>
    waitFor(() =>
      expect(mocks.save).toHaveBeenCalledWith(
        expect.objectContaining({
          onboardingTourSeen: true,
          setupTourSeen: true,
        }),
      ),
    );

  it("lets new users choose along the way and saves once at the end", async () => {
    await goToAppChoices();
    // 选择就在原来那几步里，不多出一步
    expect(dots()).toHaveLength(TOUR_STEPS.length);
    expect(app(/^Claude Code/)).toBeChecked();
    expect(app(/^Codex/)).toBeChecked();
    // 没检测到的收起来了
    expect(
      screen.queryByRole("checkbox", { name: /^Gemini CLI/ }),
    ).not.toBeInTheDocument();
    // 应用没选完，后面的步骤去不了
    expect(dots()[1]).toHaveAttribute("aria-current", "step");
    expect(dots()[2]).toBeDisabled();

    fireEvent.click(app(/^Codex/));
    next();
    fireEvent.click(app(/^MCP/));
    // 路由和聚合在讲连接模式的那一步选
    expect(
      screen.queryByRole("checkbox", { name: /^mode\.names/ }),
    ).not.toBeInTheDocument();
    goToModeChoices();
    fireEvent.click(stack());
    goToEnd();
    expect(
      screen.getByText("tutorial.setup.finishCallout"),
    ).toBeInTheDocument();
    // 到这里什么都还没写；方向键不替用户保存
    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(mocks.completeInitialSetup).not.toHaveBeenCalled();
    expect(screen.getByText("tutorial.more.title")).toBeInTheDocument();

    click("tutorial.setup.finish");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([
      [["claude"], ["mcp", "stack"]],
    ]);
    expect(screen.queryByTestId("onboarding-tour")).not.toBeInTheDocument();
  });

  it("keeps the choices while moving back and forth before saving", async () => {
    await goToFeatureChoices();
    fireEvent.click(app(/^MCP/));
    next();
    expect(screen.getByText("tutorial.providers.title")).toBeInTheDocument();
    click("tutorial.back");
    expect(app(/^MCP/)).not.toBeChecked();
    // 选好往下走过了，「在这一步跳过会怎样」就不适用了
    expect(
      screen.queryByText("tutorial.setup.featuresCallout"),
    ).not.toBeInTheDocument();
    fireEvent.click(app(/^MCP/));
    click("tutorial.back");
    fireEvent.click(app(/^Codex/));
    goToEnd();
    click("tutorial.setup.finish");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([[["claude"], []]]);
  });

  it("skips the steps about features that were just unchecked", async () => {
    await goToFeatureChoices();
    fireEvent.click(app(/^nav\.usage/));
    // 步数跟着变
    expect(dots()).toHaveLength(TOUR_STEPS.length - 1);
    expect(dots()[2]).toHaveAttribute("aria-current", "step");
    fireEvent.click(app(/^nav\.usage/));
    expect(dots()).toHaveLength(TOUR_STEPS.length);
  });

  it("does not move the focus when a choice changes", async () => {
    await goToFeatureChoices();
    const usage = app(/^nav\.usage/);
    usage.focus();
    fireEvent.click(usage);
    expect(app(/^nav\.usage/)).toHaveFocus();
  });

  it("tells fresh installs that their setup is imported once they save", async () => {
    addAnchor("provider-empty", {
      top: 200,
      left: 220,
      right: 720,
      bottom: 400,
      width: 500,
      height: 200,
    });
    const first = render(withClient(<FirstRunNoticeDialog />));
    next();
    await screen.findByText("tutorial.setup.appsTitle");
    await waitFor(() => expect(app(/^Codex/)).toBeChecked());
    next();
    next();
    expect(
      screen.getByText("tutorial.setup.providersPending"),
    ).toBeInTheDocument();
    first.unmount();

    // 老用户的空列表就是真的空，照旧说怎么添加
    mocks.settings = { onboardingTourSeen: true };
    await goToFeatureChoices();
    next();
    expect(screen.getByText("tutorial.providers.empty")).toBeInTheDocument();
  });

  it("changes only what differs for existing users", async () => {
    mocks.settings = { onboardingTourSeen: true };
    mocks.completeInitialSetup.mockResolvedValue(false);
    await goToFeatureChoices();
    fireEvent.click(app(/^MCP/));
    goToModeChoices();
    fireEvent.click(routing());
    goToEnd();
    click("tutorial.setup.finish");
    await finished();
    expect(mocks.setFeatureEnabled.mock.calls).toEqual([
      ["mcp", false],
      ["routing", false],
    ]);
    expect(mocks.setAppManaged.mock.calls).toEqual(
      APP_IDS.filter((id) => id !== "claude" && id !== "codex").map((id) => [
        id,
        false,
      ]),
    );
  });

  it("keeps apps in use checked even when they were not detected", async () => {
    mocks.settings = { onboardingTourSeen: true };
    mocks.completeInitialSetup.mockResolvedValue(false);
    mocks.getAppsInUse.mockResolvedValue(["claude", "gemini", "opencode"]);
    await goToAppChoices();
    // 没检测到，但正在用：勾着，也不收进折叠里
    expect(app(/^Gemini CLI/)).toBeChecked();
    expect(app(/^OpenCode/)).toBeChecked();
    next();
    goToEnd();
    click("tutorial.setup.finish");
    await finished();
    const kept = ["claude", "codex", "gemini", "opencode"];
    expect(mocks.setAppManaged.mock.calls).toEqual(
      APP_IDS.filter((id) => !kept.includes(id)).map((id) => [id, false]),
    );
  });

  it("falls back to the detected apps when the apps in use cannot be read", async () => {
    mocks.getAppsInUse.mockRejectedValue(new Error("db"));
    await goToAppChoices();
    expect(
      await screen.findByRole("checkbox", { name: /^Codex/ }),
    ).toBeChecked();
    expect(
      screen.queryByRole("checkbox", { name: /^Gemini CLI/ }),
    ).not.toBeInTheDocument();
  });

  it("changes nothing when an existing user skips", async () => {
    mocks.settings = { onboardingTourSeen: true };
    mocks.completeInitialSetup.mockResolvedValue(false);
    await goToAppChoices();
    expect(screen.getByText("tutorial.setup.appsCallout")).toBeInTheDocument();
    fireEvent.click(app(/^Codex/));
    click("tutorial.skip");
    await finished();
    expect(mocks.setAppManaged).not.toHaveBeenCalled();
    expect(mocks.setFeatureEnabled).not.toHaveBeenCalled();
  });

  it("stays on the last step when saving fails, and can be retried", async () => {
    mocks.completeInitialSetup.mockRejectedValueOnce(new Error("disk full"));
    await goToFeatureChoices();
    goToEnd();
    click("tutorial.setup.finish");
    await waitFor(() =>
      expect(mocks.completeInitialSetup).toHaveBeenCalledTimes(1),
    );
    const retry = await screen.findByRole("button", {
      name: "tutorial.setup.finish",
    });
    await waitFor(() => expect(retry).toBeEnabled());
    expect(screen.getByText("tutorial.more.title")).toBeInTheDocument();
    expect(mocks.save).not.toHaveBeenCalled();
    fireEvent.click(retry);
    await finished();
  });

  it("cannot be closed or paged while saving", async () => {
    let finish = () => {};
    mocks.completeInitialSetup.mockImplementation(async () => {
      await new Promise<void>((resolve) => (finish = resolve));
      return true;
    });
    await goToFeatureChoices();
    goToEnd();
    click("tutorial.setup.finish");
    await screen.findByText("common.saving");
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    expect(screen.getByText("tutorial.more.title")).toBeInTheDocument();
    expect(mocks.completeInitialSetup).toHaveBeenCalledTimes(1);
    finish();
    await finished();
  });

  it("keeps aggregation's own choice while routing is unchecked", async () => {
    await goToFeatureChoices();
    goToModeChoices();
    fireEvent.click(routing());
    expect(stack()).not.toBeChecked();
    expect(stack()).toBeDisabled();
    fireEvent.click(routing());
    expect(stack()).toBeChecked();

    // 路由没勾，这一步还在，可以退回来重新勾上
    fireEvent.click(routing());
    next();
    click("tutorial.back");
    expect(routing()).not.toBeChecked();
    goToEnd();
    click("tutorial.setup.finish");
    await finished();
    expect(mocks.completeInitialSetup).toHaveBeenCalledWith(
      ["claude", "codex"],
      ["routing"],
    );
  });

  it("carries only switching providers over to the connection modes", async () => {
    await goToFeatureChoices();
    click("tutorial.setup.providersOnly");
    // 官方账号也是供应商，授权中心留着
    expect(app(/^nav\.auth/)).toBeChecked();
    goToModeChoices();
    expect(routing()).not.toBeChecked();
    fireEvent.click(routing());
    expect(stack()).not.toBeChecked();
    expect(stack()).toBeEnabled();
    fireEvent.click(routing());
    goToEnd();
    click("tutorial.setup.finish");
    await finished();
    expect(mocks.completeInitialSetup).toHaveBeenCalledWith(
      ["claude", "codex"],
      [
        "mcp",
        "skills",
        "prompts",
        "plugins",
        "sessions",
        "usage",
        "routing",
        "stack",
      ],
    );
  });

  it("says apps go back to direct, on both steps that can turn routing off", async () => {
    await goToFeatureChoices();
    screen.getByText("tutorial.setup.providersOnlyLeaves");
    goToModeChoices();
    // 路由、聚合共用面板下面的一句，勾不勾都不变：卡片高度不能跟着点击变
    const notes = () => screen.queryAllByText("tutorial.setup.modesLeaveRoute");
    expect(notes()).toHaveLength(1);
    fireEvent.click(routing());
    expect(notes()).toHaveLength(1);
  });

  it("requires at least one app", async () => {
    await goToAppChoices();
    fireEvent.click(app(/^Claude Code/));
    fireEvent.click(app(/^Codex/));
    const nextButton = screen.getByRole("button", { name: "tutorial.next" });
    expect(nextButton).toBeDisabled();
    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(screen.getByText("tutorial.setup.appsTitle")).toBeInTheDocument();

    // 展开没检测到的应用，手动勾一个
    fireEvent.click(
      screen.getByRole("button", { name: /tutorial\.setup\.showOthers/ }),
    );
    fireEvent.click(app(/^Gemini CLI/));
    expect(nextButton).toBeEnabled();
  });

  it("needs an app that is not hidden from the sidebar", async () => {
    mocks.settings = {
      onboardingTourSeen: true,
      visibleApps: { codex: false },
    };
    await goToAppChoices();
    fireEvent.click(app(/^Claude Code/));
    // 只剩从侧栏隐藏了的 Codex：侧栏会是空的
    expect(
      screen.getByRole("button", { name: "tutorial.next" }),
    ).toBeDisabled();
  });

  it("turns on only the detected apps when a fresh install skips before choosing", async () => {
    await goToAppChoices();
    expect(
      screen.getByText("tutorial.setup.appsCalloutNewInstall"),
    ).toBeInTheDocument();
    // 这一步还没往下走，刚取消的不算
    fireEvent.click(app(/^Codex/));
    click("tutorial.skip");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([
      [["claude", "codex"], []],
    ]);
  });

  it("turns on only the detected apps when a fresh install skips on the first step", async () => {
    render(withClient(<FirstRunNoticeDialog />));
    click("tutorial.skip");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([
      [["claude", "codex"], []],
    ]);
  });

  it("turns everything on when a fresh install skips and nothing was detected", async () => {
    localStorage.setItem(
      "cc-switch-cache:installed-apps",
      JSON.stringify(Object.fromEntries(APP_IDS.map((id) => [id, false]))),
    );
    render(withClient(<FirstRunNoticeDialog />));
    click("tutorial.skip");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([[[...APP_IDS], []]]);
  });

  it("waits for detection before saving a skipped fresh install", async () => {
    // 检测一直没结果：等够 8 秒，没探到的都当没装，等于一个都没检测到
    localStorage.removeItem("cc-switch-cache:installed-apps");
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      render(withClient(<FirstRunNoticeDialog />));
      click("tutorial.skip");
      await act(() => vi.advanceTimersByTimeAsync(7000));
      expect(mocks.completeInitialSetup).not.toHaveBeenCalled();
      expect(mocks.save).not.toHaveBeenCalled();
      await act(() => vi.advanceTimersByTimeAsync(1500));
      await finished();
      expect(mocks.completeInitialSetup.mock.calls).toEqual([
        [[...APP_IDS], []],
      ]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the chosen apps when skipped on the features step", async () => {
    await goToAppChoices();
    fireEvent.click(app(/^Codex/));
    next();
    fireEvent.click(app(/^MCP/));
    click("tutorial.skip");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([[["claude"], []]]);
  });

  it("keeps every choice already passed when skipped later on", async () => {
    await goToFeatureChoices();
    fireEvent.click(app(/^MCP/));
    goToModeChoices();
    // 这一步还没往下走，刚取消的不算
    fireEvent.click(routing());
    click("tutorial.skip");
    await finished();
    expect(mocks.completeInitialSetup.mock.calls).toEqual([
      [["claude", "codex"], ["mcp"]],
    ]);
  });

  it("previews the choices for the sidebar until they are saved", async () => {
    const onSetupPreview = vi.fn();
    let finish = () => {};
    mocks.completeInitialSetup.mockImplementation(async () => {
      await new Promise<void>((resolve) => (finish = resolve));
      return true;
    });
    await goToAppChoices({ onSetupPreview });
    expect(onSetupPreview).toHaveBeenLastCalledWith({
      apps: ["claude", "codex"],
      disabledFeatures: [],
    });
    fireEvent.click(app(/^Codex/));
    next();
    fireEvent.click(app(/^MCP/));
    next();
    const chosen = { apps: ["claude"], disabledFeatures: ["mcp"] };
    expect(onSetupPreview).toHaveBeenLastCalledWith(chosen);
    // 跳过：教程先关掉，侧栏等保存完再换成设置里的
    click("tutorial.skip");
    expect(screen.queryByTestId("onboarding-tour")).not.toBeInTheDocument();
    expect(onSetupPreview).toHaveBeenLastCalledWith(chosen);
    finish();
    await finished();
    expect(onSetupPreview).toHaveBeenLastCalledWith(null);
  });
});
