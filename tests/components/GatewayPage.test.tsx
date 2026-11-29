import { fireEvent, screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";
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

  it("does not duplicate provider or account configuration in the sidebar gateway", async () => {
    render(<GatewayPage />);
    await screen.findByRole("tab", { name: "概览" });
    expect(
      screen.queryByRole("tab", { name: "供应商" }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "账号" })).not.toBeInTheDocument();
    expect(
      screen.queryByRole("tab", { name: "Agent 路由" }),
    ).not.toBeInTheDocument();
  });

  it("keeps model mappings on the sidebar gateway without provider or account CRUD", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "模型与映射" }));
    expect(
      await screen.findByText("gateway.mapping.title"),
    ).toBeInTheDocument();
    expect(screen.queryByText("模型目录")).not.toBeInTheDocument();
    expect(
      screen.getByText("gateway.mapping.providerPool"),
    ).toBeInTheDocument();
    expect(screen.queryByText("统一模型")).not.toBeInTheDocument();
    expect(screen.queryAllByLabelText("标准模型名称")).toHaveLength(0);
    expect(
      screen.queryByRole("button", { name: "新增供应商" }),
    ).not.toBeInTheDocument();
  });

  it("shows an import failure inside the dialog instead of behind it", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/gateway_scan_imports`, () =>
        HttpResponse.json([
          {
            sourceKind: "agent_provider",
            sourceRef: "claude:one",
            displayName: "Broken relay",
            protocol: "open_ai_responses",
            baseUrl: "https://broken.example",
            models: ["gpt-6.1-sol"],
            authKind: "api_key",
            authProvider: null,
            managedAccountId: null,
            fingerprint: "fp",
            alreadyImported: false,
            changed: false,
            needsApiKey: true,
          },
        ]),
      ),
      http.post(`${TAURI_ENDPOINT}/gateway_apply_imports`, () =>
        HttpResponse.json(
          "UNIQUE constraint failed: gateway_models.client_id",
          {
            status: 500,
          },
        ),
      ),
    );
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "设置" }));
    fireEvent.click(await screen.findByRole("button", { name: "扫描并预览" }));
    fireEvent.click(await screen.findByRole("checkbox"));
    fireEvent.click(await screen.findByRole("button", { name: "导入所选" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /UNIQUE constraint failed/,
    );
    expect(screen.getByText("导入现有供应商")).toBeInTheDocument();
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

  it("shows an empty trace state", async () => {
    render(<GatewayPage />);
    fireEvent.click(await screen.findByRole("tab", { name: "路由轨迹" }));
    expect(await screen.findByText(/还没有路由轨迹/)).toBeInTheDocument();
  });
});
