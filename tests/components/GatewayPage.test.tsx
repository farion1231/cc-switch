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

  it("renders the model catalog and its mappings", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "模型与映射" }));
    expect(await screen.findByText("Coding")).toBeInTheDocument();
    expect(screen.getByText(/coding/)).toBeInTheDocument();
  });

  it("shows settings with agent connection and import preview", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "设置" }));
    expect(await screen.findByText("Agent 接入")).toBeInTheDocument();
    expect(screen.getByText("从现有配置导入")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "扫描并预览" }));
    expect(
      await screen.findByText("没有可导入的现有供应商。"),
    ).toBeInTheDocument();
  });

  it("shows an empty trace state and agent routing tab", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "路由轨迹" }));
    expect(await screen.findByText(/还没有路由轨迹/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Agent 路由" }));
    expect(await screen.findByText("Claude Code")).toBeInTheDocument();
    expect(screen.getByText("Codex")).toBeInTheDocument();
  });
});
