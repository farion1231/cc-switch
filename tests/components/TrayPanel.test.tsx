import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  TrayPanel,
  formatResetCompact,
  formatResetIn,
} from "@/tray-panel/TrayPanel";
import {
  CHANGED_EVENT,
  GLASS_EVENT,
  HIDE_EVENT,
  SHOW_EVENT,
  trayPanelApi,
  type PanelPlacement,
  type PanelTexts,
  type TrayPanelState,
} from "@/tray-panel/api";
import { emitTauriEvent } from "../msw/tauriMocks";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/tray-panel/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/tray-panel/api")>()),
  trayPanelApi: {
    state: vi.fn(),
    placement: vi.fn(),
    layout: vi.fn().mockResolvedValue(undefined),
    action: vi.fn().mockResolvedValue(undefined),
    hide: vi.fn().mockResolvedValue(undefined),
  },
}));
vi.mock("@/tray-panel/UsageTab", () => ({ UsageTab: () => <div>Usage</div> }));

const texts: PanelTexts = {
  switchProvider: "Switch provider",
  searchPlaceholder: "Search providers",
  inUse: "In use",
  noMatch: "No match",
  openMain: "Open main window",
  quit: "Quit",
  settings: "Settings",
  lightweightMode: "Lightweight mode",
  openPanel: "Open panel",
  configTab: "Configuration",
  usageTab: "Usage",
  resetsIn: "Resets in {when}",
  durationDays: "{n}d",
  durationHours: "{n}h",
  durationMinutes: "{n}m",
  durationSep: " ",
  resetCredits: "{count} resets",
  paceBehind: "{elapsed}% elapsed ({diff}% under pace)",
  paceAhead: "{elapsed}% elapsed ({diff}% over pace)",
  paceFast: "{elapsed}% elapsed ({diff}% over pace, rapid)",
  paceOnPace: "{elapsed}% elapsed (on pace)",
};

const state: TrayPanelState = {
  problems: [],
  feedback: null,
  apps: [
    {
      app: "claude",
      name: "Claude Code",
      current: "default",
      mode: "Direct",
      modeKind: "direct",
      header: null,
      checkedText: null,
      attention: null,
      quota: null,
      addId: null,
      addText: "Add provider",
      rows: [
        {
          kind: "item",
          id: "nav:claude",
          text: "Open Claude Code page",
          enabled: true,
          checked: false,
          provider: null,
        },
      ],
    },
  ],
  lightweight: false,
  quitHint: null,
};

const windows: PanelPlacement = {
  seq: 1,
  platform: "windows",
  scaleFactor: 1,
  side: "left",
  edge: "bottom",
  boundsTop: -1000,
  boundsBottom: 0,
  mainWidth: 320,
  subWidth: 300,
  gap: 0,
  radius: 8,
  layout: "joined",
  glass: "frosted",
  texts,
};

const frames = new Map<number, FrameRequestCallback>();
let frameId = 0;

async function paint() {
  // 两帧：第一帧完成 DOM 绘制，第二帧才能让原生窗口区域露出新卡片。
  await act(async () => {
    for (let i = 0; i < 2; i++) {
      const pending = [...frames.values()];
      frames.clear();
      pending.forEach((callback) => callback(performance.now()));
    }
  });
}

function renderPanel(client = createTestQueryClient()) {
  return render(<TrayPanel />, {
    wrapper: ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });
}

async function openPanel(placement: PanelPlacement) {
  vi.mocked(trayPanelApi.placement).mockResolvedValue(placement);
  const view = renderPanel();
  await screen.findByRole("button", { name: "Claude Code default · Direct" });
  await paint();
  return view;
}

describe("TrayPanel window layout", () => {
  beforeEach(() => {
    frames.clear();
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => {
      frames.set(++frameId, callback);
      return frameId;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation((id) => {
      frames.delete(id);
    });
    window.localStorage.removeItem("cc-switch-tray-tab");
    vi.mocked(trayPanelApi.state).mockResolvedValue(state);
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    // jsdom 不排版；分别提供主卡片和较高子卡片的实测高度。
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
      function (this: HTMLElement) {
        const natural = this.classList.contains("tp-sub") ? 400 : 320;
        return this.style.height
          ? Number.parseFloat(this.style.height)
          : Math.max(natural, Number.parseFloat(this.style.minHeight) || 0);
      },
    );
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        return { top: 0, height: this.offsetHeight } as DOMRect;
      },
    );
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    window.localStorage.removeItem("cc-switch-tray-tab");
    delete document.documentElement.dataset.glass;
    delete document.documentElement.dataset.layout;
  });

  const linux = { ...windows, platform: "linux" };
  const claude = state.apps[0];
  const codex = { ...claude, app: "codex" as const, name: "Codex" };
  const empty = {
    ...claude,
    app: "gemini" as const,
    name: "Gemini",
    addId: "nav:add:gemini",
  };
  const mixed = { ...state, apps: [claude, empty, codex] };
  const more = { ...linux, target: { moreApps: 1 } };
  const reopen = (placement: PanelPlacement) =>
    act(async () => emitTauriEvent(SHOW_EVENT, { ...placement, seq: 2 }));

  it("only offers empty apps for adding and restores the normal panel", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue(mixed);
    vi.mocked(trayPanelApi.placement).mockResolvedValue({
      ...linux,
      target: "addProvider",
    });
    renderPanel();
    const row = await screen.findByRole("button", { name: /Gemini/ });
    expect(screen.queryByText("Claude Code")).toBeNull();
    fireEvent.click(row);
    expect(trayPanelApi.action).toHaveBeenCalledWith(empty.addId);
    await reopen(linux);
    expect(await screen.findByText("Claude Code")).toBeVisible();
  });

  it("focuses the first overflow app once and preserves the saved tab", async () => {
    window.localStorage.setItem("cc-switch-tray-tab", "usage");
    vi.mocked(trayPanelApi.state).mockResolvedValue(mixed);
    await openPanel(more);
    expect(screen.getByRole("button", { name: /Codex/ })).toHaveFocus();
    const first = screen.getByRole("button", { name: /Claude Code/ });
    first.focus();
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...mixed,
      lightweight: true,
    });
    await act(async () => emitTauriEvent(CHANGED_EVENT, {}));
    expect(first).toHaveFocus();
    await reopen(linux);
    expect(screen.getByRole("tab", { name: "Usage" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });

  it("waits for the new app order before focusing overflow on a warm open", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue(mixed);
    await openPanel(linux);
    let resolve!: (next: TrayPanelState) => void;
    const pending = new Promise<TrayPanelState>((done) => (resolve = done));
    vi.mocked(trayPanelApi.state).mockReturnValueOnce(pending);
    await reopen(more);
    await act(async () => resolve({ ...state, apps: [codex, claude] }));
    expect(screen.getByRole("button", { name: /Claude Code/ })).toHaveFocus();
  });

  it("updates Wayland glass in place when compositor blur is withdrawn and restored", async () => {
    const linux: PanelPlacement = { ...windows, platform: "linux" };
    await openPanel(linux);
    const glass = () => document.documentElement.dataset.glass;
    expect(glass()).toBe("frosted");

    const loads = vi.mocked(trayPanelApi.state).mock.calls.length;
    for (const mode of ["wayland-blur", "frosted", "wayland-blur"] as const) {
      await act(async () => {
        emitTauriEvent(GLASS_EVENT, { seq: linux.seq, glass: mode });
      });
      expect(glass()).toBe(mode);
    }
    await act(async () => {
      emitTauriEvent(GLASS_EVENT, { seq: linux.seq - 1, glass: "frosted" });
    });
    expect(glass()).toBe("wayland-blur");
    expect(trayPanelApi.state).toHaveBeenCalledTimes(loads);
  });

  it("colors only the balance amount green, like the provider card", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          quota: {
            lines: [
              {
                text: "Balance 82.10 CNY",
                left: null,
                warn: false,
                resetsAt: null,
                emphasis: "82.10 CNY",
              },
              {
                text: "Balance -24.96 CNY",
                left: null,
                warn: true,
                resetsAt: null,
                emphasis: "-24.96 CNY",
              },
            ],
            note: null,
            resetCredits: null,
          },
        },
      ],
    });
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    const { container } = renderPanel();

    const amount = await screen.findByText("82.10 CNY");
    expect(amount).toHaveClass("text-green-600");
    expect(amount.parentElement).toHaveTextContent("Balance 82.10 CNY");
    expect(amount.parentElement).not.toHaveClass("text-green-600");
    const debt = screen.getByText("Balance -24.96 CNY");
    expect(debt).toHaveClass("text-amber-500");
    expect(debt.querySelector(".text-green-600")).toBeNull();
    // 余额没有总额百分比，不画进度条
    expect(container.querySelector("[data-app-row] .rounded-full")).toBeNull();
  });

  it("keeps the workspace name out of the truncated part when accounts share an email", async () => {
    const provider = (workspace: string | null, hint: string) => ({
      name: "OpenAI Official (me@example.com)",
      hint,
      workspace,
      icon: null,
      iconColor: null,
      quota: null,
    });
    const name = "OpenAI Official (me@example.com)";
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          name: "Codex",
          current: name,
          currentWorkspace: "Acme",
          rows: [
            {
              kind: "provider",
              id: "prov:codex:acme",
              text: `${name} · Acme (routing only)`,
              enabled: true,
              checked: true,
              provider: provider("Acme", "Acme"),
            },
            {
              kind: "provider",
              id: "prov:codex:renamed",
              text: "Work",
              enabled: true,
              checked: false,
              provider: provider("Beta", "me@example.com · Beta"),
            },
            {
              kind: "provider",
              id: "prov:codex:domain",
              text: name,
              enabled: true,
              checked: false,
              provider: provider("example", "example"),
            },
            {
              kind: "provider",
              id: "prov:codex:personal",
              text: `${name} · me@example.com`,
              enabled: true,
              checked: false,
              provider: provider(null, "me@example.com"),
            },
          ],
        },
      ],
    });
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();

    const app = await screen.findByRole("button", {
      name: `Codex ${name} · Acme · Direct`,
    });
    // 名称单独一段、不参与收缩，前面的卡片名先省略
    expect(screen.getByText("· Acme")).toHaveClass("shrink-0");
    fireEvent.click(app);
    expect(await screen.findByText("· Acme (routing only)")).toHaveClass(
      "shrink-0",
    );
    expect(screen.getByText("· Beta")).toHaveClass("shrink-0");
    // 名称正好是邮箱的一段时，副标题照样显示
    expect(screen.getByText("example")).toBeVisible();
    expect(screen.getByText(`${name} · me@example.com`)).toHaveClass(
      "truncate",
    );
  });

  it("shows the frame with Open main window and Quit before the panel data arrives", async () => {
    let resolveState: (value: TrayPanelState) => void = () => {};
    vi.mocked(trayPanelApi.state).mockReturnValue(
      new Promise((resolve) => {
        resolveState = resolve;
      }),
    );
    // 主卡片的高度跟着内容走：应用行还没来时矮一截。
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
      function (this: HTMLElement) {
        return this.querySelector("[data-app-row]") ? 320 : 180;
      },
    );
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();

    const quit = await screen.findByRole("button", { name: "Quit" });
    expect(
      screen.getByRole("button", { name: "Open main window" }),
    ).toBeVisible();
    expect(screen.queryByRole("button", { name: /Claude Code/ })).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
    expect(trayPanelApi.layout).toHaveBeenCalledTimes(1);
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        seq: 1,
        width: 620,
        height: 760,
        cards: [{ x: 300, y: 580, width: 320, height: 180 }],
      }),
    );
    fireEvent.click(quit);
    expect(trayPanelApi.action).toHaveBeenCalledWith("quit");

    await act(async () => resolveState(state));
    await screen.findByRole("button", { name: "Claude Code default · Direct" });
    expect(screen.getByRole("switch")).toBeVisible();
    // 数据那次回报走 rAF：先画到固定画布，再扩原生可见区域
    expect(trayPanelApi.layout).toHaveBeenCalledTimes(1);
    await paint();
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        seq: 1,
        width: 620,
        height: 760,
        cards: [{ x: 300, y: 440, width: 320, height: 320 }],
      }),
    );
  });

  it("ignores a mount-time placement that is older than a show event already handled", async () => {
    let resolvePlacement: (value: PanelPlacement) => void = () => {};
    vi.mocked(trayPanelApi.placement).mockReturnValue(
      new Promise((resolve) => {
        resolvePlacement = resolve;
      }),
    );
    renderPanel();
    // 监听挂上之后、挂载时的方位回包之前，又弹出了一次（seq 更新）
    await act(async () => {});
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, { ...windows, seq: 2 });
    });
    await screen.findByRole("button", { name: "Claude Code default · Direct" });
    await act(async () => resolvePlacement(windows));
    await paint();
    const seqs = vi
      .mocked(trayPanelApi.layout)
      .mock.calls.map(([layout]) => layout.seq);
    expect(seqs).toContain(2);
    expect(seqs).not.toContain(1);
    expect(trayPanelApi.state).toHaveBeenCalledTimes(1);
  });

  it("waits briefly for the data on a cold open so the first frame is already complete", async () => {
    vi.mocked(trayPanelApi.state).mockImplementation(
      () =>
        new Promise((resolve) => {
          window.setTimeout(() => resolve(state), 30);
        }),
    );
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
      function (this: HTMLElement) {
        return this.querySelector("[data-app-row]") ? 320 : 180;
      },
    );
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();
    await screen.findByRole("button", { name: "Claude Code default · Direct" });
    expect(trayPanelApi.layout).toHaveBeenCalledTimes(1);
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        cards: [{ x: 300, y: 440, width: 320, height: 320 }],
      }),
    );
  });

  it("shows the previous content at once when it pops up again and the data is slow", async () => {
    await openPanel(windows);
    vi.mocked(trayPanelApi.state).mockReturnValue(new Promise(() => {}));
    const calls = vi.mocked(trayPanelApi.layout).mock.calls.length;
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, { ...windows, seq: 2 });
    });
    expect(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    ).toBeVisible();
    expect(screen.getByRole("switch")).toBeVisible();
    expect(trayPanelApi.layout).toHaveBeenCalledTimes(calls + 1);
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        seq: 2,
        cards: [{ x: 300, y: 440, width: 320, height: 320 }],
      }),
    );
  });

  it("drops the one-off feedback line when it pops up again with the previous content", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      feedback: "Codex switched to X. Restart Codex to apply",
    });
    await openPanel(windows);
    expect(screen.getByText(/Restart Codex/)).toBeVisible();
    vi.mocked(trayPanelApi.state).mockReturnValue(new Promise(() => {}));
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, { ...windows, seq: 2 });
    });
    expect(screen.queryByText(/Restart Codex/)).toBeNull();
    expect(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    ).toBeVisible();
  });

  it("keeps a feedback line that arrived while the panel was hidden", async () => {
    await openPanel(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      feedback: "Codex switched to X. Restart Codex to apply",
    });
    await act(async () => {
      emitTauriEvent(CHANGED_EVENT, null);
    });
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, { ...windows, seq: 2 });
    });
    expect(await screen.findByText(/Restart Codex/)).toBeVisible();
  });

  it("clips the first Windows frame without waiting for animation frames in a hidden window", async () => {
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();
    await screen.findByRole("button", { name: "Claude Code default · Direct" });
    expect(trayPanelApi.layout).toHaveBeenCalledWith(
      expect.objectContaining({
        width: 620,
        height: 760,
        cards: [{ x: 300, y: 440, width: 320, height: 320 }],
      }),
    );
    expect(frames.size).toBe(0);
  });

  it("cancels a pending Windows reveal when the provider list is closed before painting", async () => {
    await openPanel(windows);
    const calls = vi.mocked(trayPanelApi.layout).mock.calls.length;
    fireEvent.click(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    );
    fireEvent.keyDown(window, { key: "Escape" });
    await paint();
    expect(
      vi
        .mocked(trayPanelApi.layout)
        .mock.calls.slice(calls)
        .every(([layout]) => layout.cards.length === 1),
    ).toBe(true);
  });

  it("keeps the Windows WebView frame fixed while revealing a painted provider list", async () => {
    const { container } = await openPanel(windows);
    const main = container.querySelector<HTMLElement>(".tp-card")!;
    expect(main).toHaveStyle({ left: "300px", top: "440px" });
    const collapsed = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
    const calls = vi.mocked(trayPanelApi.layout).mock.calls.length;

    fireEvent.click(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    );
    const sub = container.querySelector<HTMLElement>(".tp-sub")!;
    expect(main).toHaveStyle({
      left: "300px",
      top: "440px",
    });
    expect(main.style.minHeight).toBe("");
    expect(sub).toHaveStyle({ left: "0px", top: "440px", height: "320px" });
    expect(trayPanelApi.layout).toHaveBeenCalledTimes(calls);
    await paint();
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        width: collapsed.width,
        height: collapsed.height,
        offsetX: collapsed.offsetX,
        offsetY: collapsed.offsetY,
        cards: [
          { x: 300, y: 440, width: 320, height: 320 },
          { x: 0, y: 440, width: 300, height: 320 },
        ],
      }),
    );

    fireEvent.keyDown(window, { key: "Escape" });
    expect(container.querySelector(".tp-sub")).toBeNull();
    expect(main).toHaveStyle({ left: "300px", top: "440px" });
    await paint();
    expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
      expect.objectContaining({
        width: collapsed.width,
        height: collapsed.height,
        offsetX: collapsed.offsetX,
        offsetY: collapsed.offsetY,
        cards: collapsed.cards,
      }),
    );
  });

  it.each(["windows", "linux"])(
    "keeps %s app rows stationary while switching and filtering different provider counts",
    async (platform) => {
      const codex = {
        ...state.apps[0],
        app: "codex" as const,
        name: "Codex",
        current: "OpenAI",
        rows: Array.from({ length: 20 }, (_, index) => ({
          kind: "provider" as const,
          id: `prov:codex:p${index}`,
          text: `Provider ${index}`,
          enabled: true,
          checked: false,
          provider: {
            name: `Provider ${index}`,
            hint: null,
            icon: null,
            iconColor: null,
            quota: null,
          },
        })),
      };
      vi.mocked(trayPanelApi.state).mockResolvedValue({
        ...state,
        apps: [state.apps[0], codex],
      });
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(
        function (this: HTMLElement) {
          const natural = this.classList.contains("tp-sub")
            ? this.textContent?.includes("Codex")
              ? 540
              : 180
            : 320;
          return this.style.height
            ? Number.parseFloat(this.style.height)
            : Math.max(natural, Number.parseFloat(this.style.minHeight) || 0);
        },
      );
      const { container } = await openPanel({
        ...windows,
        platform,
        side: "right",
      });
      const main = container.querySelector<HTMLElement>(".tp-card")!;
      const position = { left: main.style.left, top: main.style.top };
      const initial = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      const claudeRow = screen.getByRole("button", {
        name: "Claude Code default · Direct",
      });
      const codexRow = screen.getByRole("button", {
        name: "Codex OpenAI · Direct",
      });

      fireEvent.click(claudeRow);
      await paint();
      expect(main).toHaveStyle(position);
      expect(container.querySelector(".tp-sub")).toHaveStyle({
        height: "320px",
      });

      fireEvent.mouseEnter(codexRow);
      await paint();
      expect(main).toHaveStyle(position);
      expect(container.querySelector(".tp-sub")).toHaveStyle({
        height: "320px",
      });
      expect(
        screen.getByRole("button", { name: /Provider 19$/ }),
      ).toBeVisible();

      fireEvent.change(screen.getByPlaceholderText("Search providers"), {
        target: { value: "does not exist" },
      });
      await paint();
      expect(screen.getByText("No match")).toBeVisible();
      expect(main).toHaveStyle(position);
      expect(container.querySelector(".tp-sub")).toHaveStyle({
        height: "320px",
      });
      expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
        expect.objectContaining({
          cards: [
            initial.cards[0],
            { x: 320, y: initial.cards[0].y, width: 300, height: 320 },
          ],
        }),
      );

      fireEvent.mouseEnter(claudeRow);
      fireEvent.keyDown(window, { key: "Escape" });
      await paint();
      expect(main).toHaveStyle(position);
      expect(container.querySelector(".tp-sub")).toBeNull();
    },
  );

  it("re-reads settings every time it pops up so changes made in the main window show", async () => {
    const client = createTestQueryClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel(client);
    await screen.findByRole("button", { name: "Claude Code default · Direct" });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["settings"] });

    invalidate.mockClear();
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, { ...windows, seq: 2 });
    });
    await waitFor(() =>
      expect(invalidate).toHaveBeenCalledWith({ queryKey: ["settings"] }),
    );
  });

  it.each([
    { scaleFactor: 1, dpr: 1.5, side: "left" as const },
    { scaleFactor: 1, dpr: 1.5, side: "right" as const },
    { scaleFactor: 2, dpr: 2, side: "left" as const },
    { scaleFactor: 2, dpr: 2, side: "right" as const },
    { scaleFactor: 2, dpr: 3, side: "left" as const },
    { scaleFactor: 2, dpr: 3, side: "right" as const },
  ])(
    "fits Linux cards inside native bounds at $scaleFactor scale / $dpr DPR opening $side",
    async ({ scaleFactor, dpr, side }) => {
      const ratio = vi.spyOn(window, "devicePixelRatio", "get");
      ratio.mockReturnValue(dpr);
      const factor = dpr / scaleFactor;
      const { container } = await openPanel({
        ...windows,
        platform: "linux",
        scaleFactor,
        side,
      });
      const main = container.querySelector<HTMLElement>(".tp-card")!;
      expect(Number.parseFloat(main.style.width)).toBeCloseTo(320 / factor);
      expect(Number.parseFloat(main.style.maxHeight)).toBeCloseTo(760 / factor);
      const collapsed = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      expect(collapsed.width).toBeCloseTo(320);
      expect(collapsed.height).toBeCloseTo(320 * factor);

      fireEvent.click(
        screen.getByRole("button", { name: "Claude Code default · Direct" }),
      );
      await paint();
      const sub = container.querySelector<HTMLElement>(".tp-sub")!;
      expect(Number.parseFloat(sub.style.width)).toBeCloseTo(300 / factor);
      const expanded = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      expect(expanded.width).toBeCloseTo(620);
      expect(expanded.height).toBeCloseTo(collapsed.height);
      for (const [index, card] of [main, sub].entries()) {
        const bounds = expanded.cards[index];
        expect(Number.parseFloat(card.style.left) * factor).toBeCloseTo(
          bounds.x,
        );
        expect(Number.parseFloat(card.style.width) * factor).toBeCloseTo(
          bounds.width,
        );
        expect(bounds.x + bounds.width).toBeLessThanOrEqual(expanded.width);
        expect(bounds.y + bounds.height).toBeLessThanOrEqual(expanded.height);
      }

      ratio.mockReturnValue(scaleFactor);
      fireEvent.resize(window);
      await paint();
      expect(main).toHaveStyle({ width: "320px", maxHeight: "760px" });
      expect(sub).toHaveStyle({ width: "300px", height: "320px" });
      fireEvent.keyDown(window, { key: "Escape" });
      await paint();
      expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
        expect.objectContaining({
          width: 320,
          height: 320,
          cards: [{ x: 0, y: 0, width: 320, height: 320 }],
        }),
      );
    },
  );

  it.each([1, 1.25, 1.5, 2])(
    "keeps native bounds consistent at %s display scaling with larger WebView text",
    async (scaleFactor) => {
      const ratio = vi.spyOn(window, "devicePixelRatio", "get");
      ratio.mockReturnValue(scaleFactor * 1.1);
      const { container } = await openPanel({ ...windows, scaleFactor });
      const main = container.querySelector<HTMLElement>(".tp-card")!;
      expect(Number.parseFloat(main.style.width)).toBeCloseTo(320 / 1.1);
      expect(Number.parseFloat(main.style.maxHeight)).toBeCloseTo(760 / 1.1);
      const scaled = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      expect(scaled.width).toBeCloseTo(620);
      expect(scaled.height).toBe(760);
      expect(scaled.offsetX).toBeCloseTo(300);
      expect(scaled.cards[0].width).toBeCloseTo(320);
      expect(scaled.cards[0].height).toBeCloseTo(352);

      fireEvent.click(
        screen.getByRole("button", { name: "Claude Code default · Direct" }),
      );
      await paint();
      const expanded = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      expect(expanded.cards[0]).toEqual(scaled.cards[0]);
      expect(expanded.cards[1].width).toBeCloseTo(300);
      expect(expanded.cards[1].height).toBeCloseTo(352);

      // 跨屏 / 缩放变化后，同一常驻 WebView 要重新量尺寸和裁剪区域。
      ratio.mockReturnValue(scaleFactor);
      fireEvent.resize(window);
      await paint();
      expect(main).toHaveStyle({ width: "320px", maxHeight: "760px" });
      expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
        expect.objectContaining({
          cards: [
            { x: 300, y: 440, width: 320, height: 320 },
            { x: 0, y: 440, width: 300, height: 320 },
          ],
        }),
      );
    },
  );

  it.each([
    [1, 1.5, 2],
    [2, 1.5, 1],
  ])(
    "updates clipping without resize when DPR arrives after show (%s → %s → %s)",
    async (initialScale, secondScale, thirdScale) => {
      const ratio = vi.spyOn(window, "devicePixelRatio", "get");
      ratio.mockReturnValue(initialScale);
      const mediaQueries: Array<
        EventTarget & { media: string; matches: boolean }
      > = [];
      vi.stubGlobal("matchMedia", (query: string) => {
        const media = Object.assign(new EventTarget(), {
          media: query,
          matches: query === `(resolution: ${window.devicePixelRatio}dppx)`,
        });
        mediaQueries.push(media);
        return media as MediaQueryList;
      });
      const { container } = await openPanel({
        ...windows,
        scaleFactor: initialScale,
      });
      const main = container.querySelector<HTMLElement>(".tp-card")!;

      for (const [index, scaleFactor] of [secondScale, thirdScale].entries()) {
        const seq = index + 2;
        // 原生窗口收到布局后才跨屏：显示事件仍读到旧屏的 DPR。
        await act(async () => {
          emitTauriEvent(SHOW_EVENT, { ...windows, seq, scaleFactor });
        });
        await paint();
        const calls = vi.mocked(trayPanelApi.layout).mock.calls.length;

        // 画布尺寸不变，没有 resize；只分发匹配状态确实改变的媒体查询事件。
        await act(async () => {
          ratio.mockReturnValue(scaleFactor);
          for (const media of [...mediaQueries]) {
            const matches = media.media === `(resolution: ${scaleFactor}dppx)`;
            if (media.matches !== matches) {
              media.matches = matches;
              media.dispatchEvent(new Event("change"));
            }
          }
        });
        await paint();

        expect(main).toHaveStyle({ width: "320px", maxHeight: "760px" });
        expect(trayPanelApi.layout).toHaveBeenCalledTimes(calls + 1);
        expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
          expect.objectContaining({
            seq,
            width: 620,
            height: 760,
            cards: [{ x: 300, y: 440, width: 320, height: 320 }],
          }),
        );
      }
    },
  );

  it("limits both cards to the available height on small scaled displays", async () => {
    const { container } = await openPanel({ ...windows, boundsTop: -180 });
    fireEvent.click(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    );
    expect(container.querySelector(".tp-card")).toHaveStyle({
      maxHeight: "180px",
    });
    expect(container.querySelector(".tp-sub")).toHaveStyle({
      maxHeight: "180px",
    });
  });

  it.each([
    ["direct", "Direct", "text-direct-text"],
    ["route", "Route", "text-route-text"],
    ["stack", "Aggregation", "text-stack-text"],
  ] as const)(
    "colors the %s mode name with its theme color",
    async (modeKind, mode, className) => {
      vi.mocked(trayPanelApi.state).mockResolvedValue({
        ...state,
        apps: [{ ...state.apps[0], mode, modeKind }],
      });
      vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
      renderPanel();
      await screen.findByRole("button", {
        name: `Claude Code default · ${mode}`,
      });
      expect(screen.getByText(mode)).toHaveClass(className);
    },
  );

  it("shows only the provider name when an app has no mode label", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [{ ...state.apps[0], mode: "", modeKind: "direct" }],
    });
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();
    await screen.findByRole("button", { name: "Claude Code default" });
  });

  it("has no Usage tab while the usage feature is turned off", async () => {
    // 上次停在「用量」页：功能关掉后回到配置页，标签条也不显示
    window.localStorage.setItem("cc-switch-tray-tab", "usage");
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      usageEnabled: false,
    });
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();
    // 应用列表在，说明显示的是配置页
    await screen.findByRole("button", { name: /^Claude Code default/ });
    expect(screen.getByRole("tablist").parentElement).toHaveClass("hidden");
  });

  it("labels the checked row of an additive app as added, not in use", async () => {
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "opencode",
          name: "OpenCode",
          current: null,
          mode: "1 added",
          checkedText: "Added",
          rows: [
            {
              kind: "provider",
              id: "prov:opencode:a",
              text: "Alpha",
              enabled: true,
              checked: true,
              provider: {
                name: "Alpha",
                hint: null,
                icon: null,
                iconColor: null,
                quota: null,
              },
            },
          ],
        },
      ],
    });
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    renderPanel();
    const row = await screen.findByRole("button", {
      name: "OpenCode 1 added",
    });

    fireEvent.click(row);
    await paint();

    expect(screen.getByText("Added")).toBeVisible();
    expect(screen.queryByText("In use")).not.toBeInTheDocument();
  });

  it("opens Windows top/left taskbars toward the opposite edges", async () => {
    const { container } = await openPanel(windows);
    await act(async () => {
      emitTauriEvent(SHOW_EVENT, {
        ...windows,
        seq: 2,
        side: "right",
        edge: "top",
      });
    });
    const main = container.querySelector<HTMLElement>(".tp-card")!;
    await waitFor(() => expect(main).toHaveStyle({ left: "0px", top: "0px" }));
    expect(main.style.right).toBe("");
    expect(main.style.bottom).toBe("");
    fireEvent.click(
      screen.getByRole("button", { name: "Claude Code default · Direct" }),
    );
    expect(container.querySelector(".tp-sub")).toHaveStyle({
      left: "320px",
      top: "0px",
    });
  });

  it.each([
    {
      side: "left",
      edge: "top",
      mainX: 324,
      mainY: 16,
      subX: 16,
      subY: 70,
      offsetY: -16,
    },
    {
      side: "right",
      edge: "top",
      mainX: 16,
      mainY: 16,
      subX: 344,
      subY: 70,
      offsetY: -16,
    },
    {
      side: "left",
      edge: "bottom",
      mainX: 324,
      mainY: 456,
      subX: 16,
      subY: 376,
      offsetY: -776,
    },
    {
      side: "right",
      edge: "bottom",
      mainX: 16,
      mainY: 456,
      subX: 344,
      subY: 376,
      offsetY: -776,
    },
  ] as const)(
    "preserves macOS floating layout for $side/$edge expansion and collapse",
    async ({ side, edge, mainX, mainY, subX, subY, offsetY }) => {
      vi.spyOn(
        HTMLElement.prototype,
        "getBoundingClientRect",
      ).mockImplementation(function (this: HTMLElement) {
        return {
          top: this.dataset.appRow ? 110 : 50,
          height: this.offsetHeight,
        } as DOMRect;
      });
      const { container } = await openPanel({
        ...windows,
        platform: "macos",
        layout: "floating",
        glass: "native",
        side,
        edge,
        gap: 8,
        radius: 14,
        boundsTop: edge === "top" ? 0 : -900,
        boundsBottom: edge === "top" ? 900 : 0,
      });
      const main = container.querySelector<HTMLElement>(".tp-card")!;
      expect(main).toHaveStyle({ left: `${mainX}px`, top: `${mainY}px` });
      const collapsed = vi.mocked(trayPanelApi.layout).mock.lastCall![0];
      expect(collapsed).toEqual(
        expect.objectContaining({
          width: 660,
          height: 792,
          offsetX: mainX,
          offsetY,
        }),
      );

      fireEvent.click(
        screen.getByRole("button", { name: "Claude Code default · Direct" }),
      );
      expect(main).toHaveStyle({ left: `${mainX}px`, top: `${mainY}px` });
      expect(main.style.minHeight).toBe("");
      expect(main.style.right).toBe("");
      expect(main.style.bottom).toBe("");
      expect(container.querySelector(".tp-sub")).toHaveStyle({
        left: `${subX}px`,
        top: `${subY}px`,
      });
      expect(trayPanelApi.layout).toHaveBeenLastCalledWith(
        expect.objectContaining({
          width: collapsed.width,
          height: collapsed.height,
          offsetX: collapsed.offsetX,
          offsetY: collapsed.offsetY,
          cards: [
            { x: mainX, y: mainY, width: 320, height: 320 },
            { x: subX, y: subY, width: 300, height: 400 },
          ],
        }),
      );
      fireEvent.keyDown(window, { key: "Escape" });
      expect(container.querySelector(".tp-sub")).toBeNull();
      expect(trayPanelApi.layout).toHaveBeenLastCalledWith(collapsed);
      expect(window.requestAnimationFrame).not.toHaveBeenCalled();
      expect(window.cancelAnimationFrame).not.toHaveBeenCalled();
    },
  );

  it("switches apps at once on a vertical move and waits while heading for the sub panel", async () => {
    const codex = {
      ...state.apps[0],
      app: "codex" as const,
      name: "Codex",
      current: "OpenAI",
      rows: [
        { ...state.apps[0].rows[0], id: "nav:codex", text: "Open Codex page" },
      ],
    };
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [state.apps[0], codex],
    });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        return {
          ...(this.classList.contains("tp-sub")
            ? { top: 0, bottom: 400, left: 344, right: 644 }
            : { top: 50, bottom: 100, left: 16, right: 336 }),
          height: this.offsetHeight,
        } as DOMRect;
      },
    );
    const { container } = await openPanel({
      ...windows,
      platform: "macos",
      layout: "floating",
      glass: "native",
      side: "right",
      edge: "top",
      gap: 8,
      boundsTop: 0,
      boundsBottom: 900,
    });
    const subTitle = () =>
      container.querySelector(".tp-sub")?.firstElementChild?.textContent;
    const claudeRow = screen.getByRole("button", {
      name: "Claude Code default · Direct",
    });
    const codexRow = screen.getByRole("button", {
      name: "Codex OpenAI · Direct",
    });

    fireEvent.mouseEnter(claudeRow);
    await waitFor(() => expect(subTitle()).toContain("Claude Code"));
    // 刚展开：卡片自己有展开动画，内容不另做淡入
    expect(container.querySelector(".tp-sub")).not.toHaveAttribute("data-swap");

    // 竖着移到下一行：不等，立即换
    fireEvent.mouseMove(window, { clientX: 200, clientY: 80 });
    fireEvent.mouseMove(window, { clientX: 200, clientY: 120 });
    fireEvent.mouseLeave(claudeRow);
    fireEvent.mouseEnter(codexRow);
    expect(subTitle()).toContain("Codex");
    // 从另一个应用换过来：内容做一次短淡入
    expect(container.querySelector(".tp-sub")).toHaveAttribute("data-swap");

    // 斜着朝子面板移动、途经 Claude 那行：先不换；鼠标停下后再换
    fireEvent.mouseMove(window, { clientX: 200, clientY: 120 });
    fireEvent.mouseMove(window, { clientX: 230, clientY: 110 });
    fireEvent.mouseLeave(codexRow);
    fireEvent.mouseEnter(claudeRow);
    expect(subTitle()).toContain("Codex");
    await waitFor(() => expect(subTitle()).toContain("Claude Code"));

    // 移出应用行（比如移出整个面板）：子面板留着
    fireEvent.mouseLeave(claudeRow);
    expect(container.querySelector(".tp-sub")).not.toBeNull();

    // 竖着移到底部「打开主窗口」：和原生菜单一样收起子面板
    fireEvent.mouseMove(window, { clientX: 200, clientY: 300 });
    fireEvent.mouseMove(window, { clientX: 200, clientY: 340 });
    fireEvent.mouseOver(
      screen.getByRole("button", { name: "Open main window" }),
    );
    expect(container.querySelector(".tp-sub")).toBeNull();
  });
});

describe("formatResetIn", () => {
  const now = new Date("2026-10-20T10:00:00Z");
  const at = (ms: number) => new Date(now.getTime() + ms).toISOString();
  const MIN = 60_000;

  it("keeps at most two units and drops a zero second unit", () => {
    expect(formatResetIn(at((47 * 60 + 30) * MIN), now, texts)).toBe(
      "Resets in 1d 23h",
    );
    expect(formatResetIn(at(2 * 1440 * MIN), now, texts)).toBe("Resets in 2d");
    expect(formatResetIn(at((4 * 60 + 5) * MIN), now, texts)).toBe(
      "Resets in 4h 5m",
    );
    expect(formatResetIn(at(3 * 60 * MIN), now, texts)).toBe("Resets in 3h");
    expect(formatResetIn(at(12 * MIN), now, texts)).toBe("Resets in 12m");
  });

  it("rounds sub-minute waits up and hides past or invalid times", () => {
    expect(formatResetIn(at(20_000), now, texts)).toBe("Resets in 1m");
    expect(formatResetIn(at(-MIN), now, texts)).toBeNull();
    expect(formatResetIn("not a date", now, texts)).toBeNull();
  });

  it("formats compact reset countdowns without spaces", () => {
    expect(formatResetCompact(at((47 * 60 + 30) * MIN), now)).toBe("1d23h");
    expect(formatResetCompact(at(2 * 1440 * MIN), now)).toBe("2d");
    expect(formatResetCompact(at((4 * 60 + 5) * MIN), now)).toBe("4h5m");
    expect(formatResetCompact(at(3 * 60 * MIN), now)).toBe("3h");
    expect(formatResetCompact(at(12 * MIN), now)).toBe("12m");
    expect(formatResetCompact(at(20_000), now)).toBe("1m");
    expect(formatResetCompact(at(-MIN), now)).toBeNull();
    expect(formatResetCompact("not a date", now)).toBeNull();
  });
});

describe("TrayPanel compact quota presentation", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.removeItem("cc-switch-tray-tab");
  });

  it("renders compact short labels, percentages, inline balance, inline reset credits, and aligns bars across reset/no-reset blocks", async () => {
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          quota: {
            lines: [
              {
                text: "余额 4.20 CNY",
                left: null,
                warn: false,
                resetsAt: null,
                emphasis: "4.20 CNY",
              },
            ],
            note: null,
            resetCredits: null,
          },
        },
        {
          ...state.apps[0],
          app: "codex",
          name: "Codex",
          current: "OpenAI Official",
          quota: {
            lines: [
              {
                text: "5 小时剩余 100%",
                shortLabel: "5h",
                left: 100,
                warn: false,
                resetsAt: null,
                emphasis: null,
              },
              {
                text: "每周剩余 82%",
                shortLabel: "7d",
                left: 82,
                warn: false,
                resetsAt: new Date(Date.now() + 31 * 3600_000).toISOString(),
                emphasis: null,
              },
            ],
            note: null,
            resetCredits: 2,
          },
        },
        {
          ...state.apps[0],
          app: "gemini",
          name: "Gemini CLI",
          current: "Google",
          quota: {
            lines: [
              {
                text: "Pro 剩余 90%",
                shortLabel: "Pro",
                left: 90,
                warn: false,
                resetsAt: null,
                emphasis: null,
              },
              {
                text: "Flash 剩余 75%",
                shortLabel: "Flash",
                left: 75,
                warn: false,
                resetsAt: null,
                emphasis: null,
              },
            ],
            note: null,
            resetCredits: null,
          },
        },
      ],
    });

    const { container } = renderPanel();

    // 单行余额纵向居中内联展示，完整文案保留在 title
    const balance = await screen.findByText("4.20 CNY");
    expect(balance).toHaveAttribute("title", "余额 4.20 CNY");
    expect(balance).toHaveClass("text-green-600");

    // 紧凑四列短标签 + 百分比 + ↻×2 内联徽章
    expect(screen.getByText("5h")).toHaveAttribute("title", "5 小时剩余 100%");
    expect(screen.getByText("100%")).toBeVisible();
    expect(screen.getByText("7d")).toBeVisible();
    expect(screen.getByText("82%")).toBeVisible();
    expect(screen.getByText("↻×2")).toHaveAttribute("title", "2 resets");
    expect(screen.getByText(/^↻1d/)).toBeVisible();

    // 无重置时间的块（Gemini CLI）与带重置时间的块共用四列网格，进度条对齐
    const grids = container.querySelectorAll("[data-quota-grid]");
    expect(grids).toHaveLength(2);
    grids.forEach((grid) => {
      expect(grid).toHaveAttribute("data-quota-grid", "4col");
    });
  });

  it("renders zero and negative balances inline like positive balances in both main and sub panels", async () => {
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "codex",
          name: "Codex",
          current: "Zhipu GLM",
          quota: {
            lines: [
              {
                text: "余额 0.00 CNY",
                left: null,
                warn: true,
                resetsAt: null,
                emphasis: "0.00 CNY",
              },
            ],
            note: null,
            resetCredits: null,
          },
          rows: [
            {
              kind: "provider",
              id: "prov:codex:deepseek",
              text: "DeepSeek",
              enabled: true,
              checked: false,
              provider: {
                name: "DeepSeek",
                hint: "platform.deepseek.com",
                icon: null,
                iconColor: null,
                quota: {
                  lines: [
                    {
                      text: "余额 4.16 CNY",
                      left: null,
                      warn: false,
                      resetsAt: null,
                      emphasis: "4.16 CNY",
                    },
                  ],
                  note: null,
                  resetCredits: null,
                },
              },
            },
            {
              kind: "provider",
              id: "prov:codex:zhipu",
              text: "Zhipu GLM",
              enabled: true,
              checked: true,
              provider: {
                name: "Zhipu GLM",
                hint: "open.bigmodel.cn",
                icon: null,
                iconColor: null,
                quota: {
                  lines: [
                    {
                      text: "余额 -24.96 CNY",
                      left: null,
                      warn: true,
                      resetsAt: null,
                      emphasis: "-24.96 CNY",
                    },
                  ],
                  note: null,
                  resetCredits: null,
                },
              },
            },
          ],
        },
      ],
    });

    const { container } = renderPanel();

    // 主面板应用行：零余额同样收进右侧内联，不额外换行也不画进度条
    const mainBalance = await screen.findByText("0.00 CNY");
    expect(mainBalance).toHaveAttribute("title", "余额 0.00 CNY");
    expect(mainBalance).toHaveClass("text-amber-600");
    expect(screen.queryByText("余额 0.00 CNY")).toBeNull();

    // 展开子面板：正余额和欠费统一收进标题行右侧，无进度条
    fireEvent.click(screen.getByRole("button", { name: /Codex/ }));
    const positive = await screen.findByText("4.16 CNY");
    expect(positive).toHaveAttribute("title", "余额 4.16 CNY");
    expect(positive).toHaveClass("text-green-600");

    const negative = screen.getByText("-24.96 CNY");
    expect(negative).toHaveAttribute("title", "余额 -24.96 CNY");
    expect(negative).toHaveClass("text-amber-600");
    expect(screen.queryByText("余额 -24.96 CNY")).toBeNull();
    expect(
      container.querySelector(
        '[data-app-row] .rounded-full, [data-nav="sub"] .rounded-full',
      ),
    ).toBeNull();
  });

  it("shows every Antigravity window, widens the label column for long short labels, and draws used-mode bars as used", async () => {
    const line = (shortLabel: string, left: number) => ({
      text: `${shortLabel} ${100 - left}%`,
      shortLabel,
      left,
      warn: false,
      resetsAt: new Date(Date.now() + 5 * 3600_000).toISOString(),
      emphasis: null,
    });
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "agy",
          name: "Antigravity",
          current: "Google Official",
          quota: {
            lines: [
              line("Gemini 5h", 91),
              line("Gemini 7d", 98),
              line("Claude 5h", 100),
              line("Claude 7d", 0),
              line("Argon 7d", 60),
            ],
            note: null,
            resetCredits: null,
            showsUsed: true,
          },
        },
      ],
    });

    const { container } = renderPanel();

    // 五档都在，周限不再被截掉
    expect(await screen.findByText("Claude 7d")).toBeVisible();
    expect(screen.getByText("Argon 7d")).toBeVisible();

    // 列宽按最长的短名（9 个字符）放宽，至少 50px
    const grid = container.querySelector("[data-quota-grid]") as HTMLElement;
    expect(grid.style.gridTemplateColumns).toContain("max(50px, 10ch)");

    // 「已用」显示：数字是已用，进度条也画已用的部分
    expect(screen.getByText("9%")).toBeVisible();
    const bars = grid.querySelectorAll<HTMLElement>(".rounded-full > span");
    expect(bars[0].style.width).toBe("9%");
    expect(bars[3].style.width).toBe("100%");
  });

  it("renders pace markers in tray quota bars when windowSeconds is provided", async () => {
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "agy",
          name: "Antigravity",
          current: "default",
          quota: {
            lines: [
              {
                text: "Gemini 5h used 5%",
                shortLabel: "Gemini 5h",
                left: 95,
                warn: false,
                // 5 小时已过 1 小时（20%），已用 5% → 低于进度
                resetsAt: new Date(Date.now() + 4 * 3600_000).toISOString(),
                windowSeconds: 5 * 3600,
                emphasis: null,
              },
              {
                text: "Gemini 7d used 38%",
                shortLabel: "Gemini 7d",
                left: 62,
                warn: false,
                // 7 天已过 2 天（≈29%），已用 38% → 偏快（+9%）
                resetsAt: new Date(
                  Date.now() + 5 * 24 * 3600_000,
                ).toISOString(),
                windowSeconds: 7 * 24 * 3600,
                emphasis: null,
              },
              {
                text: "Claude 7d used 55%",
                shortLabel: "Claude 7d",
                left: 45,
                warn: false,
                // 7 天已过 2 天（≈29%），已用 55% → 极快（+26%）
                resetsAt: new Date(
                  Date.now() + 5 * 24 * 3600_000,
                ).toISOString(),
                windowSeconds: 7 * 24 * 3600,
                emphasis: null,
              },
              {
                text: "Claude 5h used 0%",
                shortLabel: "Claude 5h",
                left: 100,
                warn: false,
                resetsAt: null,
                windowSeconds: 5 * 3600,
                emphasis: null,
              },
            ],
            note: null,
            resetCredits: null,
            showsUsed: true,
          },
        },
      ],
    });

    const { container } = renderPanel();
    expect(await screen.findByText("Gemini 5h")).toBeVisible();

    const markers =
      container.querySelectorAll<HTMLElement>("[data-pace-marker]");
    expect(markers).toHaveLength(3);
    expect(markers[0]).toHaveAttribute("data-pace-marker", "behind");
    expect(markers[1]).toHaveAttribute("data-pace-marker", "ahead");
    expect(markers[2]).toHaveAttribute("data-pace-marker", "fast");
    expect(
      container.querySelector('[title*="under pace"]'),
    ).toBeInTheDocument();
    expect(
      container.querySelector('[title*="over pace)"]'),
    ).toBeInTheDocument();
    expect(container.querySelector('[title*="rapid"]')).toBeInTheDocument();
  });

  it("hides pace markers and pace tooltips when hidePace is enabled", async () => {
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "agy",
          name: "Antigravity",
          current: "default",
          quota: {
            lines: [
              {
                text: "Gemini 5h used 5%",
                shortLabel: "Gemini 5h",
                left: 95,
                warn: false,
                resetsAt: new Date(Date.now() + 4 * 3600_000).toISOString(),
                windowSeconds: 5 * 3600,
                emphasis: null,
              },
              {
                text: "Claude 7d used 55%",
                shortLabel: "Claude 7d",
                left: 45,
                warn: false,
                resetsAt: new Date(
                  Date.now() + 5 * 24 * 3600_000,
                ).toISOString(),
                windowSeconds: 7 * 24 * 3600,
                emphasis: null,
              },
            ],
            note: null,
            resetCredits: null,
            showsUsed: true,
            hidePace: true,
          },
        },
      ],
    });

    const { container } = renderPanel();
    expect(await screen.findByText("Gemini 5h")).toBeVisible();
    expect(container.querySelectorAll("[data-pace-marker]")).toHaveLength(0);
    expect(
      container.querySelector('[title*="under pace"]'),
    ).not.toBeInTheDocument();
    expect(container.querySelector('[title*="rapid"]')).not.toBeInTheDocument();
  });

  it("anchors tray pace marker to queriedAt and hides it after passing resetsAt while open", async () => {
    vi.useFakeTimers();
    const baseNow = Date.parse("2026-12-08T10:00:00Z");
    vi.setSystemTime(baseNow);
    try {
      // 场景 1：2 小时前采集的旧快照（5h 窗口当时剩 4h → 已过 20%），已用 35% → 锚定为 ahead
      // 场景 2：20 秒后到重置点，面板打开期间越过重置点应自动隐藏闸刀
      const queriedAt = baseNow - 2 * 3600_000;
      const staleResetsAt = new Date(queriedAt + 4 * 3600_000).toISOString();
      const soonResetsAt = new Date(baseNow + 20_000).toISOString();

      vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
      vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
      vi.mocked(trayPanelApi.state).mockResolvedValue({
        ...state,
        apps: [
          {
            ...state.apps[0],
            app: "agy",
            name: "Antigravity",
            current: "default",
            quota: {
              lines: [
                {
                  text: "Gemini 5h used 35%",
                  shortLabel: "Gemini 5h",
                  left: 65,
                  warn: false,
                  resetsAt: staleResetsAt,
                  windowSeconds: 5 * 3600,
                  emphasis: null,
                },
                {
                  text: "Claude 5h used 50%",
                  shortLabel: "Claude 5h",
                  left: 50,
                  warn: false,
                  resetsAt: soonResetsAt,
                  windowSeconds: 5 * 3600,
                  emphasis: null,
                },
              ],
              note: null,
              resetCredits: null,
              showsUsed: true,
              queriedAt,
            },
          },
        ],
      });

      const { container } = renderPanel();
      await act(async () => {
        await Promise.resolve();
      });

      const markers =
        container.querySelectorAll<HTMLElement>("[data-pace-marker]");
      expect(markers).toHaveLength(2);
      // 第一条旧快照锚定在 queriedAt（20%），已用 35% → ahead 而非漂成 behind
      expect(markers[0]).toHaveAttribute("data-pace-marker", "ahead");
      expect(markers[0].style.left).toBe("20%");

      // 面板一直开着推进 35 秒，越过第二条的重置点（20 秒后）→ 第二条闸刀自动消失，第一条保留
      await act(async () => {
        vi.advanceTimersByTime(35_000);
      });
      const remainingMarkers =
        container.querySelectorAll<HTMLElement>("[data-pace-marker]");
      expect(remainingMarkers).toHaveLength(1);
      expect(remainingMarkers[0]).toHaveAttribute("data-pace-marker", "ahead");
      await act(async () => emitTauriEvent(HIDE_EVENT, undefined));
      await act(async () => {
        vi.advanceTimersByTime(3 * 3600_000);
      });
      expect(container.querySelector("[data-pace-marker]")).toBe(
        remainingMarkers[0],
      );
      await act(async () =>
        emitTauriEvent(SHOW_EVENT, { ...windows, seq: windows.seq + 1 }),
      );
      expect(container.querySelector("[data-pace-marker]")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("hides pace markers for exhausted tray tiers and keeps red fast overshoot on warning used-mode bars", async () => {
    const resetsAt = new Date(Date.now() + 4 * 3600_000).toISOString();
    vi.mocked(trayPanelApi.layout).mockResolvedValue(undefined);
    vi.mocked(trayPanelApi.placement).mockResolvedValue(windows);
    vi.mocked(trayPanelApi.state).mockResolvedValue({
      ...state,
      apps: [
        {
          ...state.apps[0],
          app: "agy",
          name: "Antigravity",
          current: "default",
          quota: {
            lines: [
              {
                text: "Gemini 5h used 100%",
                shortLabel: "Gemini 5h",
                left: 0,
                warn: true,
                resetsAt,
                windowSeconds: 5 * 3600,
                emphasis: null,
              },
              {
                text: "Claude 5h used 100%",
                shortLabel: "Claude 5h",
                left: 0.4,
                warn: true,
                resetsAt,
                windowSeconds: 5 * 3600,
                emphasis: null,
              },
              {
                text: "Gemini 7d used 90%",
                shortLabel: "Gemini 7d",
                left: 10,
                warn: true,
                resetsAt: new Date(
                  Date.now() + 6 * 24 * 3600_000,
                ).toISOString(),
                windowSeconds: 7 * 24 * 3600,
                emphasis: null,
              },
            ],
            note: null,
            resetCredits: null,
            showsUsed: true,
          },
        },
      ],
    });

    const { container } = renderPanel();
    expect(await screen.findByText("Gemini 7d")).toBeVisible();

    const grid = container.querySelector("[data-quota-grid]") as HTMLElement;
    const markers = grid.querySelectorAll<HTMLElement>("[data-pace-marker]");
    expect(markers).toHaveLength(1);
    expect(markers[0]).toHaveAttribute("data-pace-marker", "fast");

    const fills = grid.querySelectorAll<HTMLElement>(".rounded-full > span");
    expect(fills).toHaveLength(3);
    expect(fills[0].style.backgroundImage).toBe("");
    expect(fills[1].style.backgroundImage).toBe("");
    expect(fills[2].style.backgroundImage).toContain("var(--quota-pace-fast)");
  });
});
