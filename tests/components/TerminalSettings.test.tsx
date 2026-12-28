import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { TerminalSelect } from "@/components/settings/TerminalSettings";

const platform = vi.hoisted(() => ({ os: "windows" }));
vi.mock("@/lib/platform", () => ({
  isMac: () => platform.os === "mac",
  isWindows: () => platform.os === "windows",
  isLinux: () => platform.os === "linux",
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

it.each(["windows", "mac", "linux"])(
  "offers Pebrel only on Windows (%s)",
  (os) => {
    platform.os = os;
    const onChange = vi.fn();
    render(<TerminalSelect onChange={onChange} />);
    fireEvent.keyDown(screen.getByRole("combobox"), { key: "ArrowDown" });
    const option = screen.queryByRole("option", {
      name: "settings.terminal.options.windows.pebrel",
    });
    if (os === "windows") {
      fireEvent.click(option!);
      expect(onChange).toHaveBeenCalledWith("pebrel");
    } else {
      expect(option).toBeNull();
    }
  },
);
