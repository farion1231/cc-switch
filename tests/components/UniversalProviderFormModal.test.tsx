import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { UniversalProviderFormModal } from "@/components/universal/UniversalProviderFormModal";
import type { UniversalProvider } from "@/types";

vi.mock("@/hooks/useDarkMode", () => ({
  useDarkMode: () => false,
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <pre data-testid="json-editor">{value}</pre>
  ),
}));

vi.mock("@/components/ProviderIcon", () => ({
  ProviderIcon: () => null,
}));

vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: React.ReactNode;
    footer?: React.ReactNode;
  }) =>
    isOpen ? (
      <div>
        {children}
        {footer}
      </div>
    ) : null,
}));

const makeProvider = (id: string, apiKey: string): UniversalProvider => ({
  id,
  name: `Provider ${id}`,
  providerType: "newapi",
  baseUrl: "https://api.example.com",
  apiKey,
  apps: { claude: true, codex: true, gemini: true },
  models: {},
});

describe("UniversalProviderFormModal state reset", () => {
  it("resets showApiKey to password mode when switching providers or reopening", () => {
    const first = makeProvider("p1", "sk-first");
    const second = makeProvider("p2", "sk-second");

    const { rerender } = render(
      <UniversalProviderFormModal
        isOpen
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={first}
      />,
    );

    const apiKeyInput = () =>
      document.getElementById("apiKey") as HTMLInputElement;
    expect(apiKeyInput()).toHaveAttribute("type", "password");

    const toggleButton = apiKeyInput().parentElement?.querySelector("button");
    expect(toggleButton).not.toBeNull();
    fireEvent.click(toggleButton!);
    expect(apiKeyInput()).toHaveAttribute("type", "text");

    rerender(
      <UniversalProviderFormModal
        isOpen
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={second}
      />,
    );
    expect(apiKeyInput()).toHaveAttribute("type", "password");
    expect(apiKeyInput()).toHaveValue("sk-second");

    fireEvent.click(apiKeyInput().parentElement!.querySelector("button")!);
    expect(apiKeyInput()).toHaveAttribute("type", "text");

    rerender(
      <UniversalProviderFormModal
        isOpen={false}
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={second}
      />,
    );
    rerender(
      <UniversalProviderFormModal
        isOpen
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={second}
      />,
    );
    expect(apiKeyInput()).toHaveAttribute("type", "password");
  });
});

describe("UniversalProviderFormModal blank models", () => {
  const claudeEnv = () =>
    JSON.parse(screen.getAllByTestId("json-editor")[0].textContent!).env;

  // 与后端 to_claude_provider 的回落顺序对应
  it("previews and hints the main model for blank tiers", () => {
    render(
      <UniversalProviderFormModal
        isOpen
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={{
          ...makeProvider("p1", "sk-first"),
          models: { claude: { model: "relay-main", haikuModel: "" } },
        }}
      />,
    );

    expect(claudeEnv()).toMatchObject({
      ANTHROPIC_MODEL: "relay-main",
      ANTHROPIC_DEFAULT_HAIKU_MODEL: "relay-main",
      ANTHROPIC_DEFAULT_OPUS_MODEL: "relay-main",
    });
    expect(screen.getAllByPlaceholderText("relay-main")).toHaveLength(3);

    fireEvent.change(screen.getByDisplayValue("relay-main"), {
      target: { value: "" },
    });
    expect(claudeEnv()).toMatchObject({
      ANTHROPIC_MODEL: "claude-sonnet-5-5",
      ANTHROPIC_DEFAULT_HAIKU_MODEL: "claude-haiku-5-5",
      ANTHROPIC_DEFAULT_SONNET_MODEL: "claude-sonnet-5-5",
      ANTHROPIC_DEFAULT_OPUS_MODEL: "claude-opus-5-5",
    });
    expect(screen.getByPlaceholderText("claude-opus-5-5")).toHaveValue("");
  });
});

describe("UniversalProviderFormModal Codex base URL preview", () => {
  // 与后端 to_codex_provider 的规则对应
  it.each([
    ["https://api.example.com", "https://api.example.com/v1"],
    ["https://api.example.com/", "https://api.example.com/v1"],
    ["https://api.example.com/v1", "https://api.example.com/v1"],
    ["https://api.example.com/v1/", "https://api.example.com/v1"],
    ["https://api.example.com/openai", "https://api.example.com/openai"],
    ["api.example.com", "api.example.com/v1"],
  ])("previews %s as %s", (baseUrl, expected) => {
    render(
      <UniversalProviderFormModal
        isOpen
        onClose={vi.fn()}
        onSave={vi.fn()}
        editingProvider={{ ...makeProvider("p1", "sk-first"), baseUrl }}
      />,
    );

    const { config } = JSON.parse(
      screen.getAllByTestId("json-editor")[1].textContent!,
    );
    expect(config).toContain(`base_url = "${expected}"`);
  });
});
