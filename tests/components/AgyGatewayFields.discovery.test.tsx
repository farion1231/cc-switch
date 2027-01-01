import { act, fireEvent, screen, within } from "@testing-library/react";
import { useForm } from "react-hook-form";
import { describe, expect, it, vi } from "vitest";
import { Form } from "@/components/ui/form";
import {
  AgyGatewayFields,
  agyGatewayFromSettings,
  type AgyWireProtocol,
} from "@/components/providers/forms/AgyGatewayFields";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { renderWithQueryClient as render } from "../utils/testQueryClient";

vi.mock("@/lib/api/model-fetch", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/model-fetch")>()),
  fetchModelsForConfig: vi.fn(),
  showFetchModelsError: vi.fn(),
}));

const draft = agyGatewayFromSettings({ gateway: { models: ["gemini-kept"] } });

function Gateway({
  apiKey = "fixture",
  baseUrl = "https://relay.example",
  wireProtocol = "genai",
  customHeaders = draft.headers,
  proxyUrl = "",
}: {
  apiKey?: string;
  baseUrl?: string;
  wireProtocol?: AgyWireProtocol;
  customHeaders?: Record<string, string>;
  proxyUrl?: string;
}) {
  const form = useForm();
  return (
    <Form {...form}>
      <AgyGatewayFields
        apiKey={apiKey}
        baseUrl={baseUrl}
        upstreamStreamMode="auto"
        onUpstreamStreamModeChange={vi.fn()}
        proxyUrl={proxyUrl}
        onProxyUrlChange={vi.fn()}
        value={{ ...draft, wireProtocol, headers: customHeaders }}
        onChange={vi.fn()}
      />
    </Form>
  );
}

const fetchButton = () =>
  screen.getByRole("button", { name: "providerForm.fetchModels" });

describe("Antigravity model discovery", () => {
  it.each([
    { apiKey: "changed" },
    { baseUrl: "https://other.example" },
    { wireProtocol: "openai" as const },
    { customHeaders: { "X-Tenant": "other" } },
  ])(
    "forgets the fetched list but keeps configured models after changing %o",
    async (props) => {
      vi.mocked(fetchModelsForConfig).mockResolvedValueOnce([
        { id: "old", ownedBy: null },
      ]);
      const view = render(<Gateway />);
      fireEvent.click(fetchButton());
      const dialog = await screen.findByRole("dialog");
      fireEvent.click(
        within(dialog).getByRole("button", { name: "common.cancel" }),
      );
      expect(
        screen.getByText("providerForm.modelPicker.title"),
      ).toBeInTheDocument();
      view.rerender(<Gateway {...props} />);
      expect(fetchButton()).toBeEnabled();
      expect(screen.getByDisplayValue("gemini-kept")).toBeInTheDocument();
    },
  );

  it("ignores late results across an A → B → A change, even while the new request is pending", async () => {
    let finish!: (models: FetchedModel[]) => void;
    let fail!: (error: Error) => void;
    vi.mocked(fetchModelsForConfig)
      .mockReturnValueOnce(
        new Promise((resolve) => {
          finish = resolve;
        }),
      )
      .mockReturnValueOnce(
        new Promise((_, reject) => {
          fail = reject;
        }),
      )
      .mockResolvedValueOnce([{ id: "current", ownedBy: null }]);
    const view = render(<Gateway />);
    fireEvent.click(fetchButton());
    view.rerender(<Gateway apiKey="other" />);
    expect(fetchButton()).toBeEnabled();
    fireEvent.click(fetchButton());
    await act(async () => finish([{ id: "stale", ownedBy: null }]));
    expect(fetchButton()).toBeDisabled();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    view.rerender(<Gateway />);
    fireEvent.click(fetchButton());
    const dialog = await screen.findByRole("dialog");
    await act(async () => fail(new Error("outdated")));
    expect(showFetchModelsError).not.toHaveBeenCalled();
    expect(within(dialog).getByText("current")).toBeInTheDocument();
    expect(within(dialog).queryByText("stale")).not.toBeInTheDocument();
  });

  it("passes the trimmed provider proxy URL when fetching models", async () => {
    vi.mocked(fetchModelsForConfig).mockResolvedValueOnce([
      { id: "gemini-proxied", ownedBy: null },
    ]);
    render(<Gateway proxyUrl=" socks5://127.0.0.1:1080 " />);
    fireEvent.click(fetchButton());
    await screen.findByRole("dialog");
    expect(fetchModelsForConfig).toHaveBeenLastCalledWith(
      "https://relay.example",
      "fixture",
      false,
      undefined,
      undefined,
      expect.objectContaining({
        apiFormat: "google-generative-ai",
        proxyUrl: "socks5://127.0.0.1:1080",
      }),
    );
  });
});
