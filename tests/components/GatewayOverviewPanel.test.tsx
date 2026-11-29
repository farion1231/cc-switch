import { beforeAll, describe, expect, it } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { GatewayOverviewPanel } from "@/components/gateway/GatewayOverviewPanel";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
} from "@/types/gateway";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";

const model: GatewayModel = {
  id: "m1",
  clientId: "coding",
  displayName: "Coding",
  family: null,
  contextWindow: null,
  maxOutputTokens: null,
  inputModalities: ["text"],
  reasoningLevels: [],
  defaultReasoningLevel: null,
  aliases: [],
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

const provider: GatewayProvider = {
  id: "p1",
  name: "Alpha",
  protocol: "anthropic_messages",
  baseUrl: "https://alpha.example.test",
  headers: {},
  extraBody: {},
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

const offering: GatewayOffering = {
  id: "o1",
  providerId: provider.id,
  modelId: model.id,
  upstreamModel: "coding-upstream",
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

beforeAll(async () => {
  i18n.addResourceBundle("zh", "translation", zh, true, true);
  await i18n.changeLanguage("zh");
});

describe("GatewayOverviewPanel", () => {
  it("edits the unified model inline and saves on the button", async () => {
    const saved: GatewayModel[] = [];
    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_model`,
        async ({ request }) => {
          const body = (await request.json()) as { model: GatewayModel };
          saved.push(body.model);
          return HttpResponse.json(null);
        },
      ),
    );

    render(
      <GatewayOverviewPanel
        overview={{
          running: true,
          gatewayBaseUrl: "http://127.0.0.1:15721/gateway",
          attachedAgents: [],
          providerCount: 1,
          accountCount: 1,
          modelCount: 1,
          groupCount: 1,
        }}
        loading={false}
        error={null}
        models={[model]}
        offerings={[offering]}
        providers={[provider]}
      />,
    );

    fireEvent.click(
      await screen.findByRole("button", { name: "编辑统一模型 Coding" }),
    );
    const name = await screen.findByLabelText("统一名称");
    fireEvent.change(name, { target: { value: "Coding Standard" } });
    fireEvent.click(screen.getByRole("button", { name: "保存模型" }));

    await waitFor(() => expect(saved).toHaveLength(1));
    expect(saved[0].displayName).toBe("Coding Standard");
    expect(
      screen.queryByRole("button", { name: "保存模型" }),
    ).not.toBeInTheDocument();
  });

  it("saves and leaves edit mode when clicking outside the card", async () => {
    const saved: GatewayModel[] = [];
    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_model`,
        async ({ request }) => {
          const body = (await request.json()) as { model: GatewayModel };
          saved.push(body.model);
          return HttpResponse.json(null);
        },
      ),
    );

    render(
      <div>
        <div data-testid="outside">outside</div>
        <GatewayOverviewPanel
          overview={{
            running: true,
            gatewayBaseUrl: "http://127.0.0.1:15721/gateway",
            attachedAgents: [],
            providerCount: 1,
            accountCount: 1,
            modelCount: 1,
            groupCount: 1,
          }}
          loading={false}
          error={null}
          models={[model]}
          offerings={[offering]}
          providers={[provider]}
        />
      </div>,
    );

    fireEvent.click(
      await screen.findByRole("button", { name: "编辑统一模型 Coding" }),
    );
    fireEvent.change(await screen.findByLabelText("统一名称"), {
      target: { value: "Coding Outside" },
    });
    fireEvent.mouseDown(screen.getByTestId("outside"));

    await waitFor(() => expect(saved).toHaveLength(1));
    expect(saved[0].displayName).toBe("Coding Outside");
    await waitFor(() =>
      expect(screen.queryByLabelText("统一名称")).not.toBeInTheDocument(),
    );
  });
});
