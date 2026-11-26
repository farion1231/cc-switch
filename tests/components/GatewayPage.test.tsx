import { fireEvent, screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { GatewayPage } from "@/components/gateway/GatewayPage";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (_key: string, options?: Record<string, unknown>) =>
      String(options?.defaultValue ?? _key).replace(
        "{{agents}}",
        String(options?.agents ?? ""),
      ),
    i18n: { resolvedLanguage: "zh", language: "zh" },
  }),
}));

describe("GatewayPage", () => {
  it("renders the gateway address and enabled catalogue", async () => {
    render(<GatewayPage />);
    expect(
      await screen.findByText("http://127.0.0.1:15721/gateway"),
    ).toBeInTheDocument();
    expect(screen.getByText("已接入 Agent：claude、codex")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "路由组" }));
    expect(await screen.findByText("Coding")).toBeInTheDocument();
  });

  it("shows providers and their protocol", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "供应商" }));
    expect(await screen.findByText("测试供应商")).toBeInTheDocument();
    expect(screen.getByText(/anthropic_messages/)).toBeInTheDocument();
  });
});
