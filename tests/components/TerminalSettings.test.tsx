import { beforeEach, describe, expect, it, vi } from "vitest";
import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { TerminalSelect } from "@/components/settings/TerminalSettings";
import { renderWithQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({ detect: vi.fn(), platform: "macos" }));
vi.mock("@/lib/api/terminals", () => ({
  detectAvailableTerminals: mocks.detect,
}));
vi.mock("@/lib/platform", () => ({
  isMac: () => mocks.platform === "macos",
  isWindows: () => mocks.platform === "windows",
  isLinux: () => mocks.platform === "linux",
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

const catalogs: Record<string, string[]> = {
  macos: [
    "terminal",
    "iterm2",
    "alacritty",
    "kitty",
    "ghostty",
    "otty",
    "wezterm",
    "kaku",
    "warp",
  ],
  windows: ["cmd", "powershell", "wt"],
  linux: [
    "gnome-terminal",
    "konsole",
    "xfce4Terminal",
    "alacritty",
    "kitty",
    "ghostty",
    "ptyxis",
    "gnomeConsole",
    "terminator",
    "wezterm",
    "foot",
  ],
};
const ids: Record<string, string> = {
  xfce4Terminal: "xfce4-terminal",
  gnomeConsole: "kgx",
};
const label = (platform: string, key: string) =>
  `settings.terminal.options.${platform}.${key === "gnome-terminal" ? "gnomeTerminal" : key}`;

beforeEach(() => {
  mocks.platform = "macos";
  mocks.detect.mockReset();
  mocks.detect.mockResolvedValue(
    catalogs.macos.map((id) => ({ id, installed: id === "terminal" })),
  );
});

async function open() {
  const user = userEvent.setup();
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "settings.terminal.title" }),
    ).not.toHaveAttribute("aria-busy"),
  );
  await user.click(
    screen.getByRole("button", { name: "settings.terminal.title" }),
  );
  return user;
}

describe("installed terminal selection", () => {
  for (const [platform, terminals] of Object.entries(catalogs)) {
    it.each(terminals)(
      `selects the detected %s terminal on ${platform} without offering missing terminals`,
      async (key) => {
        mocks.platform = platform;
        const id = ids[key] ?? key;
        mocks.detect.mockResolvedValue(
          terminals.map((k) => ({ id: ids[k] ?? k, installed: k === key })),
        );
        const onChange = vi.fn();
        renderWithQueryClient(
          <TerminalSelect value={id} onChange={onChange} />,
        );
        const user = await open();
        const options = screen.getAllByRole("menuitemradio");
        expect(options).toHaveLength(1);
        expect(options[0]).toHaveTextContent(label(platform, key));
        await user.click(options[0]);
        expect(onChange).toHaveBeenCalledWith(id);
      },
    );
  }

  it("keeps a missing saved preference and allows selecting an installed replacement", async () => {
    const onChange = vi.fn();
    renderWithQueryClient(<TerminalSelect value="kaku" onChange={onChange} />);
    const user = await open();
    const saved = screen.getByRole("menuitemradio", {
      name: /options.macos.kaku/,
    });
    expect(saved).toHaveAttribute("aria-disabled", "true");
    expect(saved).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("status", { hidden: true })).toHaveTextContent(
      "settings.terminal.preferredMissing",
    );
    expect(onChange).not.toHaveBeenCalled();
    await user.click(
      screen.getByRole("menuitemradio", { name: /options.macos.terminal/ }),
    );
    expect(onChange).toHaveBeenCalledWith("terminal");
  });

  it("shows all supported choices on demand and keeps the menu open", async () => {
    renderWithQueryClient(<TerminalSelect onChange={vi.fn()} />);
    const user = await open();
    await user.click(
      screen.getByRole("menuitemcheckbox", {
        name: "settings.terminal.showAll",
      }),
    );
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(9);
    expect(
      screen.getByRole("menuitemradio", { name: /options.macos.warp/ }),
    ).not.toHaveAttribute("aria-disabled");
  });

  it("refreshes installation state without overwriting the saved preference", async () => {
    const onChange = vi.fn();
    renderWithQueryClient(<TerminalSelect value="kaku" onChange={onChange} />);
    const user = await open();
    mocks.detect.mockResolvedValue(
      catalogs.macos.map((id) => ({
        id,
        installed: ["terminal", "kaku"].includes(id),
      })),
    );
    await user.click(
      screen.getByRole("menuitem", { name: "settings.terminal.refresh" }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("menuitemradio", { name: label("macos", "kaku") }),
      ).not.toHaveAttribute("aria-disabled"),
    );
    expect(screen.queryByRole("status", { hidden: true })).toBeNull();
    expect(onChange).not.toHaveBeenCalled();
  });

  it("permits manual selection when detection fails and recovers on refresh", async () => {
    mocks.detect.mockRejectedValueOnce(new Error("not available"));
    renderWithQueryClient(<TerminalSelect onChange={vi.fn()} />);
    const user = await open();
    expect(screen.getByRole("status", { hidden: true })).toHaveTextContent(
      "settings.terminal.detectionFailed",
    );
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(9);
    expect(
      screen.getByRole("menuitemradio", { name: /options.macos.warp/ }),
    ).not.toHaveAttribute("aria-disabled");
    await user.click(
      screen.getByRole("menuitem", { name: "settings.terminal.refresh" }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("status", { hidden: true })).toBeNull(),
    );
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(1);
  });

  it("keeps an unknown saved terminal visible without replacing it", async () => {
    const onChange = vi.fn();
    renderWithQueryClient(
      <TerminalSelect value="removed-terminal" onChange={onChange} />,
    );
    await open();
    expect(
      screen.getByRole("menuitemradio", { name: "removed-terminal" }),
    ).toHaveAttribute("aria-checked", "true");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("supports keyboard navigation and selection", async () => {
    mocks.detect.mockResolvedValue(
      catalogs.macos.map((id) => ({
        id,
        installed: ["terminal", "kaku"].includes(id),
      })),
    );
    const onChange = vi.fn();
    renderWithQueryClient(<TerminalSelect onChange={onChange} />);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "settings.terminal.title" }),
      ).not.toHaveAttribute("aria-busy"),
    );
    const user = userEvent.setup();
    screen.getByRole("button", { name: "settings.terminal.title" }).focus();
    await user.keyboard("{ArrowDown}{ArrowDown}{Enter}");
    expect(onChange).toHaveBeenCalledWith("kaku");
  });
});
