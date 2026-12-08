import { render, screen } from "@testing-library/react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import "@testing-library/jest-dom";
import { TerminalSelect } from "@/components/settings/TerminalSettings";

const platform = vi.hoisted(() => ({
  mac: false,
  windows: true,
  linux: false,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@/lib/platform", () => ({
  isMac: () => platform.mac,
  isWindows: () => platform.windows,
  isLinux: () => platform.linux,
}));

vi.mock("@/components/ui/select", () => ({
  Select: ({
    value,
    children,
  }: {
    value: string;
    children: React.ReactNode;
  }) => (
    <div data-testid="select" data-value={value}>
      {children}
    </div>
  ),
  SelectTrigger: ({ children }: { children: React.ReactNode }) => (
    <div>{children}</div>
  ),
  SelectValue: () => null,
  SelectContent: ({ children }: { children: React.ReactNode }) => (
    <div>{children}</div>
  ),
  SelectItem: ({
    value,
    children,
  }: {
    value: string;
    children: React.ReactNode;
  }) => <div data-testid={`option-${value}`}>{children}</div>,
}));

describe("TerminalSelect Pebrel option", () => {
  beforeEach(() => {
    platform.mac = false;
    platform.windows = false;
    platform.linux = false;
  });

  it("includes Pebrel on Windows", () => {
    platform.windows = true;
    render(<TerminalSelect value="pebrel" onChange={vi.fn()} />);
    expect(screen.getByTestId("select")).toHaveAttribute(
      "data-value",
      "pebrel",
    );
    expect(screen.getByTestId("option-pebrel")).toHaveTextContent(
      "settings.terminal.options.windows.pebrel",
    );
  });

  it("includes Pebrel on macOS", () => {
    platform.mac = true;
    render(<TerminalSelect value="pebrel" onChange={vi.fn()} />);
    expect(screen.getByTestId("option-pebrel")).toHaveTextContent(
      "settings.terminal.options.macos.pebrel",
    );
  });

  it("includes Pebrel on Linux", () => {
    platform.linux = true;
    render(<TerminalSelect value="pebrel" onChange={vi.fn()} />);
    expect(screen.getByTestId("option-pebrel")).toHaveTextContent(
      "settings.terminal.options.linux.pebrel",
    );
  });
});
