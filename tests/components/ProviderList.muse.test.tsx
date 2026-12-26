import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { ProviderList } from "@/components/providers/ProviderList";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

const card = (id: string): Provider => ({
  id,
  name: `Relay ${id}`,
  settingsConfig: {
    endpoint_transport: { base_url: `https://${id}.example.com/v1` },
  },
  category: "custom",
});

describe("Muse Code provider list", () => {
  it("shows one provider in use and lets the others be switched to", () => {
    const onSwitch = vi.fn();
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <ProviderList
          appId="muse"
          providers={{ a: card("a"), b: card("b") }}
          currentProviderId="a"
          onSwitch={onSwitch}
          onEdit={vi.fn()}
          onDelete={vi.fn()}
          onDuplicate={vi.fn()}
          onOpenWebsite={vi.fn()}
        />
      </QueryClientProvider>,
    );

    expect(screen.getByText("providerCard.status.inUse")).toBeInTheDocument();
    // Switch-mode cards: no add / remove membership like the additive apps.
    expect(
      screen.queryByRole("button", { name: /providerCard\.action\.remove/ }),
    ).not.toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: /providerCard\.action\.switch/ }),
    );
    expect(onSwitch).toHaveBeenCalledWith(expect.objectContaining({ id: "b" }));
  });
});
