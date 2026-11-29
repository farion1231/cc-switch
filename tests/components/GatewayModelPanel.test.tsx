import { beforeAll, describe, expect, it } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import zh from "@/i18n/locales/zh.json";
import { GatewayModelPanel } from "@/components/gateway/GatewayModelPanel";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
} from "@/types/gateway";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";

function model(id: string, displayName: string): GatewayModel {
  return {
    id,
    clientId: `client-${id}`,
    displayName,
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
}

const provider: GatewayProvider = {
  id: "provider-a",
  name: "Alpha Provider",
  protocol: "anthropic_messages",
  baseUrl: "https://alpha.example.test",
  headers: {},
  extraBody: {},
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

const offering: GatewayOffering = {
  id: "offering-a",
  providerId: provider.id,
  modelId: "model-charlie",
  upstreamModel: "alpha-upstream",
  enabled: true,
  createdAt: 1,
  updatedAt: 1,
};

beforeAll(async () => {
  i18n.addResourceBundle("zh", "translation", zh, true, true);
  await i18n.changeLanguage("zh");
});

describe("GatewayModelPanel", () => {
  it("shows deduplicated standard names in ascending order", async () => {
    render(
      <GatewayModelPanel
        models={[
          model("model-charlie", "Charlie"),
          model("model-alpha", "Alpha"),
          model("model-bravo", "Bravo"),
          model("model-alpha-copy", "Alpha"),
        ]}
        offerings={[offering]}
        providers={[provider]}
        loading={false}
        onError={() => undefined}
      />,
    );

    const input = await screen.findByLabelText("标准模型名称");
    fireEvent.focus(input);
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([
      "Alpha",
      "Bravo",
      "Charlie",
    ]);
  });

  it("adds a typed standard name to the options and saves that mapping", async () => {
    const savedModels: GatewayModel[] = [];
    const savedOfferings: GatewayOffering[] = [];
    const removedModels: string[] = [];

    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_model`,
        async ({ request }) => {
          const body = (await request.json()) as { model: GatewayModel };
          savedModels.push(body.model);
          return HttpResponse.json(null);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_offering`,
        async ({ request }) => {
          const body = (await request.json()) as { offering: GatewayOffering };
          savedOfferings.push(body.offering);
          return HttpResponse.json(null);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/gateway_delete_model`,
        async ({ request }) => {
          const body = (await request.json()) as { modelId: string };
          removedModels.push(body.modelId);
          return HttpResponse.json(null);
        },
      ),
    );

    render(
      <GatewayModelPanel
        models={[
          model("model-charlie", "Charlie"),
          model("model-alpha", "Alpha"),
          model("model-bravo", "Bravo"),
          model("model-alpha-copy", "Alpha"),
        ]}
        offerings={[offering]}
        providers={[provider]}
        loading={false}
        onError={(reason) => {
          throw reason;
        }}
      />,
    );

    const input = await screen.findByLabelText("标准模型名称");
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "Delta" } });
    expect(
      await screen.findByRole("option", { name: "创建“Delta”" }),
    ).toBeInTheDocument();
    fireEvent.keyDown(input, { key: "Enter" });

    // 新名称立刻出现在候选列表中，并保持升序、去重。
    fireEvent.focus(input);
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([
      "Alpha",
      "Bravo",
      "Charlie",
      "Delta",
    ]);

    fireEvent.click(screen.getByRole("button", { name: "保存映射" }));
    await waitFor(() =>
      expect(savedModels.map((item) => item.displayName)).toEqual(["Delta"]),
    );
    expect(savedOfferings).toHaveLength(1);
    expect(savedOfferings[0].modelId).toBe(savedModels[0].id);
    expect(removedModels.sort()).toEqual([
      "model-alpha",
      "model-alpha-copy",
      "model-bravo",
      "model-charlie",
    ]);
  });

  it("keeps standard names with different letter case as separate options", async () => {
    render(
      <GatewayModelPanel
        models={[
          model("model-upper", "Kimi-k3"),
          model("model-lower", "kimi-k3"),
        ]}
        offerings={[offering]}
        providers={[provider]}
        loading={false}
        onError={(reason) => {
          throw reason;
        }}
      />,
    );

    const input = await screen.findByLabelText("标准模型名称");
    fireEvent.focus(input);
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual([
      "kimi-k3",
      "Kimi-k3",
    ]);
  });

  it("saves standard names that differ only by letter case as separate models", async () => {
    const secondOffering: GatewayOffering = {
      ...offering,
      id: "offering-b",
      upstreamModel: "beta-upstream",
    };
    const savedModels: GatewayModel[] = [];
    const savedOfferings: GatewayOffering[] = [];

    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_model`,
        async ({ request }) => {
          const body = (await request.json()) as { model: GatewayModel };
          savedModels.push(body.model);
          return HttpResponse.json(null);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_offering`,
        async ({ request }) => {
          const body = (await request.json()) as { offering: GatewayOffering };
          savedOfferings.push(body.offering);
          return HttpResponse.json(null);
        },
      ),
      http.post(`${TAURI_ENDPOINT}/gateway_delete_model`, () =>
        HttpResponse.json(null),
      ),
    );

    render(
      <GatewayModelPanel
        models={[model("model-old", "Old")]}
        offerings={[offering, secondOffering]}
        providers={[provider]}
        loading={false}
        onError={(reason) => {
          throw reason;
        }}
      />,
    );

    const inputs = await screen.findAllByLabelText("标准模型名称");
    fireEvent.focus(inputs[0]);
    fireEvent.change(inputs[0], { target: { value: "Kimi-k3" } });
    fireEvent.keyDown(inputs[0], { key: "Enter" });
    fireEvent.focus(inputs[1]);
    fireEvent.change(inputs[1], { target: { value: "kimi-k3" } });
    fireEvent.keyDown(inputs[1], { key: "Enter" });

    fireEvent.click(screen.getByRole("button", { name: "保存映射" }));

    await waitFor(() => expect(savedModels).toHaveLength(2));
    expect(savedModels.map((item) => item.displayName).sort()).toEqual([
      "Kimi-k3",
      "kimi-k3",
    ]);
    expect(new Set(savedModels.map((item) => item.id)).size).toBe(2);
    expect(savedOfferings).toHaveLength(2);
    expect(new Set(savedOfferings.map((item) => item.modelId)).size).toBe(2);
  });

  it("selects an existing standard name and saves that model", async () => {
    const savedOfferings: GatewayOffering[] = [];

    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_offering`,
        async ({ request }) => {
          const body = (await request.json()) as { offering: GatewayOffering };
          savedOfferings.push(body.offering);
          return HttpResponse.json(null);
        },
      ),
    );

    render(
      <GatewayModelPanel
        models={[model("model-alpha", "Alpha"), model("model-bravo", "Bravo")]}
        offerings={[offering]}
        providers={[provider]}
        loading={false}
        onError={(reason) => {
          throw reason;
        }}
      />,
    );

    const input = await screen.findByLabelText("标准模型名称");
    fireEvent.focus(input);
    fireEvent.click(await screen.findByRole("option", { name: "Bravo" }));

    fireEvent.click(screen.getByRole("button", { name: "保存映射" }));
    await waitFor(() => expect(savedOfferings).toHaveLength(1));
    expect(savedOfferings[0].modelId).toBe("model-bravo");
  });

  it("removes persisted standard models without a mapping after saving", async () => {
    const savedModels: GatewayModel[] = [];
    const removedModels: string[] = [];

    server.use(
      http.post(
        `${TAURI_ENDPOINT}/gateway_upsert_model`,
        async ({ request }) => {
          const body = (await request.json()) as { model: GatewayModel };
          savedModels.push(body.model);
          return HttpResponse.json(null);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/gateway_delete_model`,
        async ({ request }) => {
          const body = (await request.json()) as { modelId: string };
          removedModels.push(body.modelId);
          return HttpResponse.json(null);
        },
      ),
    );

    render(
      <GatewayModelPanel
        models={[
          model("model-charlie", "Charlie"),
          model("model-unused", "Unused"),
        ]}
        offerings={[offering]}
        providers={[provider]}
        loading={false}
        onError={(reason) => {
          throw reason;
        }}
      />,
    );

    const input = await screen.findByLabelText("标准模型名称");
    fireEvent.focus(input);
    fireEvent.click(await screen.findByRole("option", { name: "Charlie" }));

    fireEvent.click(screen.getByRole("button", { name: "保存映射" }));

    await waitFor(() => expect(removedModels).toEqual(["model-unused"]));
    expect(savedModels.map((item) => item.displayName)).toEqual(["Charlie"]);
    fireEvent.focus(screen.getByLabelText("标准模型名称"));
    const options = await screen.findAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["Charlie"]);
  });
});
