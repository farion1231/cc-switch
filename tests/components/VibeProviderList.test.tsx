import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ReactElement } from "react";
import type { Provider } from "@/types";
import { ProviderList } from "@/components/providers/ProviderList";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("sonner", () => ({
  toast: {
    success: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
    error: vi.fn(),
  },
}));

// Vibe 的「已添加 / 默认」现读 get_vibe_live_state；这里直接给一份状态，省掉一次后端调用
const vibeLiveState = vi.fn();
vi.mock("@/hooks/useVibe", () => ({
  useVibeLiveState: (enabled: boolean) =>
    enabled
      ? vibeLiveState()
      : { data: undefined, isPending: false, error: null },
}));

vi.mock("@/hooks/useDragSort", () => ({
  useDragSort: (providers: Record<string, Provider>) => ({
    sortedProviders: Object.values(providers),
    sensors: [],
    handleDragEnd: vi.fn(),
  }),
}));

vi.mock("@dnd-kit/sortable", async () => {
  const actual = await vi.importActual<any>("@dnd-kit/sortable");
  return {
    ...actual,
    useSortable: () => ({
      setNodeRef: vi.fn(),
      attributes: {},
      listeners: {},
      transform: null,
      transition: null,
      isDragging: false,
    }),
  };
});

vi.mock("@/hooks/useStreamCheck", () => ({
  useStreamCheck: () => ({ checkProvider: vi.fn(), isChecking: () => false }),
}));

vi.mock("@/components/providers/ProviderCard", () => ({
  ProviderCard: ({ provider, presentation }: any) => (
    <div data-testid={`card-${provider.id}`}>
      {presentation.status && (
        <span data-testid={`status-${provider.id}`}>
          {presentation.status.label}
        </span>
      )}
      {presentation.chips.map((chip: any) => (
        <span key={chip.key} data-testid={`chip-${provider.id}`}>
          {chip.label}
        </span>
      ))}
      {presentation.buttons.map((button: any) => (
        <button
          key={button.key}
          data-testid={`${button.key}-${provider.id}`}
          disabled={Boolean(button.disabledReason)}
          onClick={button.onClick}
        >
          {button.label}
        </button>
      ))}
      {(presentation.menuItems ?? []).map((item: any) => (
        <button
          key={item.key}
          data-testid={`menu-${item.key}-${provider.id}`}
          onClick={item.onSelect}
        >
          {item.label}
        </button>
      ))}
    </div>
  ),
}));

function renderWithClient(ui: ReactElement) {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      {ui}
    </QueryClientProvider>,
  );
}

const official: Provider = {
  id: "mistral",
  name: "Mistral Vibe",
  category: "official",
  settingsConfig: { defaultModel: "mistral-medium-3.5" },
};

const relay: Provider = {
  id: "relay",
  name: "Relay",
  category: "third_party",
  settingsConfig: {
    provider: {
      name: "relay",
      api_base: "https://relay.example/v1",
      api_style: "openai",
      backend: "generic",
    },
    models: [
      { name: "mistral-medium-3.5", alias: "relay-fast", provider: "relay" },
    ],
    defaultModel: "relay-fast",
  },
};

const pending: Provider = {
  id: "pending",
  name: "Pending",
  category: "custom",
  settingsConfig: {
    provider: {
      name: "pending",
      api_base: "https://pending.example/v1",
      api_style: "openai",
      backend: "generic",
    },
    models: [
      { name: "mistral-small", alias: "pending-small", provider: "pending" },
    ],
    defaultModel: "pending-small",
  },
};

const baseProps = {
  currentProviderId: "",
  onSwitch: vi.fn(),
  onEdit: vi.fn(),
  onDelete: vi.fn(),
  onRemoveFromConfig: vi.fn(),
  onSetAsDefault: vi.fn(),
  onDuplicate: vi.fn(),
  onOpenWebsite: vi.fn(),
  onOpenTerminal: vi.fn(),
};

describe("ProviderList for Vibe", () => {
  it("marks the provider Vibe actually uses as the default and reads membership from the live config", () => {
    vibeLiveState.mockReturnValue({
      data: {
        providerIds: ["mistral", "relay"],
        activeModel: "relay-fast",
        activeProviderId: "relay",
      },
      isPending: false,
      error: null,
    });

    renderWithClient(
      <ProviderList
        {...baseProps}
        appId="vibe"
        providers={{ mistral: official, relay, pending }}
      />,
    );

    // 配置里默认模型指着的这家：标「默认」，默认那家不能移除
    expect(screen.getByTestId("status-relay")).toHaveTextContent(
      "providerCard.status.default",
    );
    expect(screen.getByTestId("chip-relay")).toHaveTextContent(
      "providerCard.chip.defaultModel",
    );
    expect(screen.getByTestId("remove-relay")).toBeDisabled();

    // 官方卡由 Vibe 自带：永远在「已添加」，没有添加 / 移除，只能设成默认
    expect(screen.getByTestId("chip-mistral")).toHaveTextContent(
      "providerCard.chip.official",
    );
    expect(screen.queryByTestId("remove-mistral")).not.toBeInTheDocument();
    expect(screen.queryByTestId("add-mistral")).not.toBeInTheDocument();

    // 没写进 Vibe 配置的那家还留在「可添加」
    expect(screen.getByTestId("add-pending")).toBeInTheDocument();
  });

  it.each([
    [official, "setDefault-mistral"],
    [relay, "menu-setDefault-relay"],
  ] as const)("can reapply a changed alias on the active card", (p, key) => {
    vibeLiveState.mockReturnValue({
      data: {
        providerIds: ["mistral", "relay"],
        activeProviderId: p.id,
        activeModel: "previous-alias",
      },
      isPending: false,
      error: null,
    });
    renderWithClient(
      <ProviderList {...baseProps} appId="vibe" providers={{ [p.id]: p }} />,
    );
    fireEvent.click(screen.getByTestId(key));
    expect(baseProps.onSetAsDefault).toHaveBeenCalledWith(p, undefined);
  });
  it("adds a provider to the Vibe config and sets one as default through the card actions", () => {
    vibeLiveState.mockReturnValue({
      data: {
        providerIds: ["mistral", "relay"],
        activeModel: "relay-fast",
        activeProviderId: "relay",
      },
      isPending: false,
      error: null,
    });

    renderWithClient(
      <ProviderList
        {...baseProps}
        appId="vibe"
        providers={{ mistral: official, relay, pending }}
      />,
    );

    fireEvent.click(screen.getByTestId("add-pending"));
    expect(baseProps.onSwitch).toHaveBeenCalledWith(pending);

    // 官方卡在「更多」里没有别的操作：设成默认就是它主操作位上的按钮
    fireEvent.click(screen.getByTestId("setDefault-mistral"));
    expect(baseProps.onSetAsDefault).toHaveBeenCalledWith(official, undefined);
  });

  it("treats Vibe's built-in default as the official card when no provider is active", () => {
    vibeLiveState.mockReturnValue({
      data: {
        providerIds: ["mistral"],
        activeModel: "",
        activeProviderId: null,
      },
      isPending: false,
      error: null,
    });

    renderWithClient(
      <ProviderList
        {...baseProps}
        appId="vibe"
        providers={{ mistral: official }}
      />,
    );

    expect(screen.getByTestId("status-mistral")).toHaveTextContent(
      "providerCard.status.default",
    );
  });
});
