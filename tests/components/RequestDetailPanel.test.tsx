import { fireEvent, screen, waitFor } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { RequestDetailPanel } from "@/components/usage/RequestDetailPanel";
import type { RequestLog } from "@/types/usage";

const useRequestDetailMock = vi.hoisted(() => vi.fn());
const copyTextMock = vi.hoisted(() => vi.fn());

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options && "value" in options ? `${key}:${options.value}` : key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));

vi.mock("@/lib/clipboard", () => ({
  copyText: (text: string) => copyTextMock(text),
}));

vi.mock("@/lib/query/usage", () => ({
  useRequestDetail: (id: string) => useRequestDetailMock(id),
}));

const log = (overrides: Partial<RequestLog>): RequestLog => ({
  requestId: "req_1",
  providerId: "p1",
  providerName: "GitHub Copilot",
  appType: "claude",
  model: "claude-opus-5-5",
  costMultiplier: "1",
  inputTokens: 3_066,
  freshInputTokens: 3_066,
  outputTokens: 1_512,
  cacheReadTokens: 71_300,
  cacheCreationTokens: 2_048,
  inputCostUsd: "0.0123",
  outputCostUsd: "0.0302",
  cacheReadCostUsd: "0.0143",
  cacheCreationCostUsd: "0.0102",
  totalCostUsd: "0.0670",
  isStreaming: true,
  latencyMs: 26_400,
  firstTokenMs: 3_200,
  statusCode: 200,
  createdAt: 1_759_212_000,
  ...overrides,
});

const renderWith = (request: RequestLog) => {
  useRequestDetailMock.mockReturnValue({ data: request, isLoading: false });
  render(
    <RequestDetailPanel requestId={request.requestId} onClose={vi.fn()} />,
  );
};

describe("RequestDetailPanel", () => {
  it("copies the full request ID even when the row truncates it", async () => {
    const longId =
      "resp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    copyTextMock.mockResolvedValue(undefined);
    renderWith(log({ requestId: longId }));

    fireEvent.click(
      screen.getByRole("button", { name: "usage.detail.copyRequestId" }),
    );

    await waitFor(() => expect(copyTextMock).toHaveBeenCalledWith(longId));
  });

  it.each([
    { reasoningEffort: "high", expected: "high" },
    { reasoningEffort: "none", expected: "none" },
    { reasoningEffort: null, expected: "—" },
    { reasoningEffort: undefined, expected: "—" },
  ])(
    "shows recorded reasoning effort $reasoningEffort in the details",
    ({ reasoningEffort, expected }) => {
      renderWith(log({ reasoningEffort }));

      const label = screen.getByText("usage.reasoningEffort");
      expect(label.nextElementSibling).toHaveTextContent(expected);
    },
  );

  it("splits Fast and long context out of the provider multiplier", () => {
    renderWith(
      log({
        appType: "codex",
        costMultiplier: "3",
        pricingTier: "fast,long_context",
      }),
    );

    const value = (label: string) => screen.getByText(label).nextElementSibling;
    expect(value("usage.fastMode")).toHaveTextContent("×2");
    expect(value("usage.longContext")).toHaveTextContent(
      "usage.longContextRate",
    );
    expect(value("usage.costMultiplier")).toHaveTextContent("×1.5");
  });

  it("shows Fast alone without a multiplier row when the provider adds none", () => {
    renderWith(
      log({ appType: "codex", costMultiplier: "2", pricingTier: "fast" }),
    );

    expect(screen.getByText("usage.fastMode")).toBeInTheDocument();
    expect(screen.queryByText("usage.costMultiplier")).toBeNull();
    expect(screen.queryByText("usage.longContext")).toBeNull();
  });

  it.each([
    ["peak", "usage.peakPrice"],
    ["off_peak", "usage.offPeakPrice"],
  ])("names the DeepSeek price period (%s)", (pricingTier, expected) => {
    renderWith(log({ model: "deepseek-v4.1-flash", pricingTier }));

    expect(
      screen.getByText("usage.pricePeriod").nextElementSibling,
    ).toHaveTextContent(expected);
    expect(screen.queryByText("usage.longContext")).toBeNull();
  });

  it("shows speed, first token and duration for routed requests", () => {
    renderWith(log({}));

    expect(screen.getByText("usage.requestDetail")).toBeInTheDocument();
    // 1512 / (26.4 - 3.2) ≈ 65
    expect(screen.getByText("usage.speedValue:65")).toBeInTheDocument();
    expect(screen.getByText("3.2s")).toHaveAttribute("title", "3,200 ms");
    expect(screen.getByText("26.4s")).toHaveAttribute("title", "26,400 ms");
    expect(screen.getByText("$0.0670")).toBeInTheDocument();
  });

  it("explains why short outputs have no speed", () => {
    renderWith(
      log({ outputTokens: 64, latencyMs: 2_400, firstTokenMs: 1_900 }),
    );

    expect(screen.getByText("usage.detail.speedTooFew")).toBeInTheDocument();
  });

  it("explains why buffered burst outputs have no speed", () => {
    renderWith(log({ outputTokens: 2_000, latencyMs: 350, firstTokenMs: 200 }));

    expect(screen.getByText("usage.detail.speedBurst")).toBeInTheDocument();
  });

  it("explains failed requests and guards invalid negative first-token values", () => {
    renderWith(
      log({
        statusCode: 500,
        outputTokens: 500,
        latencyMs: 4_000,
        firstTokenMs: -1,
      }),
    );

    expect(screen.getByText("usage.detail.speedFailed")).toBeInTheDocument();
    expect(screen.queryByText("usage.detail.firstToken")).toBeNull();
  });

  it("shows an estimated speed and duration for session logs", () => {
    renderWith(
      log({
        dataSource: "session_log",
        firstTokenMs: undefined,
        outputTokens: 1_800,
        latencyMs: 20_000,
      }),
    );

    // 1800 / 20 s，含首字等待
    expect(
      screen.getByText("usage.speedEstimatedValue:90"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.durationEstimated"),
    ).toBeInTheDocument();
    expect(screen.getByText("20.0s")).toBeInTheDocument();
    expect(screen.queryByText("usage.detail.firstToken")).toBeNull();
  });

  it.each(["codex_session", "kimi_session"])(
    "shows the estimated first token for %s",
    (dataSource) => {
      renderWith(
        log({
          dataSource,
          firstTokenMs: 3_300,
          outputTokens: 1_800,
          latencyMs: 20_000,
        }),
      );

      expect(
        screen.getByText("usage.detail.firstTokenEstimated"),
      ).toBeInTheDocument();
      expect(screen.getByText("3.3s")).toBeInTheDocument();
      // 速度仍按整段耗时估
      expect(
        screen.getByText("usage.speedEstimatedValue:90"),
      ).toBeInTheDocument();
      expect(screen.queryByText("usage.detail.firstToken")).toBeNull();
    },
  );

  it("shows Kimi's actual model and first token while keeping the short-output speed threshold", () => {
    renderWith(
      log({
        appType: "kimi",
        providerId: "_kimi_session",
        providerName: "Kimi Code (Session)",
        dataSource: "kimi_session",
        model: "agnes-3.0-flash",
        firstTokenMs: 10_061,
        latencyMs: 10_228,
        outputTokens: 2,
      }),
    );
    expect(screen.getByText("agnes-3.0-flash")).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.firstTokenEstimated"),
    ).toBeInTheDocument();
    expect(screen.getByText("10.1s")).toBeInTheDocument();
    expect(screen.getByText("10.2s")).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.speedEstimateTooFew"),
    ).toBeInTheDocument();
  });

  it("explains why short session-log outputs have no estimate", () => {
    renderWith(
      log({
        dataSource: "session_log",
        firstTokenMs: undefined,
        outputTokens: 120,
        latencyMs: 6_000,
      }),
    );

    expect(
      screen.getByText("usage.detail.speedEstimateTooFew"),
    ).toBeInTheDocument();
    expect(screen.getByText("6.0s")).toBeInTheDocument();
  });

  it("explains why sub-second session-log replies have no estimate and shows exact ms tooltip on TTFT", () => {
    renderWith(
      log({
        appType: "agy",
        dataSource: "agy_session",
        outputTokens: 300,
        latencyMs: 800,
        firstTokenMs: 420,
      }),
    );

    expect(
      screen.getByText("usage.detail.speedEstimateTooShort"),
    ).toBeInTheDocument();
    expect(screen.getByText("0.4s")).toHaveAttribute("title", "420 ms");
    expect(screen.getByText("0.8s")).toHaveAttribute("title", "800 ms");
  });

  it("explains burst-capped and failed session-log speed exclusions", () => {
    renderWith(
      log({
        dataSource: "agy_session",
        outputTokens: 20_000,
        latencyMs: 1_500,
        firstTokenMs: 200,
      }),
    );
    expect(screen.getByText("usage.detail.speedBurst")).toBeInTheDocument();

    renderWith(
      log({
        dataSource: "pi_session",
        statusCode: 499,
        outputTokens: 1_000,
        latencyMs: 10_000,
      }),
    );
    expect(screen.getByText("usage.detail.speedFailed")).toBeInTheDocument();
  });

  it("says session logs have no timing data", () => {
    renderWith(
      log({
        dataSource: "codex_session",
        firstTokenMs: undefined,
        latencyMs: 0,
      }),
    );

    expect(
      screen.getByText("usage.detail.noTimingSession"),
    ).toBeInTheDocument();
    // 供应商已经叫「会话日志」：不再重复列来源和内部的供应商 ID
    expect(screen.queryByText("usage.detail.source")).not.toBeInTheDocument();
    expect(
      screen.queryByText("usage.detail.providerId"),
    ).not.toBeInTheDocument();
  });

  it("shows fresh input net of both cache reads and cache writes", () => {
    renderWith(
      log({
        appType: "codex",
        model: "gpt-6-sol",
        inputTokens: 1_000,
        freshInputTokens: 100,
        cacheReadTokens: 300,
        cacheCreationTokens: 600,
      }),
    );

    expect(
      screen.getByText("100 (usage.rawInputLabel: 1,000)"),
    ).toBeInTheDocument();
  });

  it("shows the error and a retry button when loading fails", () => {
    const refetch = vi.fn();
    useRequestDetailMock.mockReturnValue({
      data: undefined,
      isLoading: false,
      error: "ambiguous column name: created_at",
      refetch,
    });
    render(<RequestDetailPanel requestId="req_1" onClose={vi.fn()} />);

    expect(screen.getByText("usage.requestLoadFailed")).toBeInTheDocument();
    expect(
      screen.getByText("ambiguous column name: created_at"),
    ).toBeInTheDocument();
    expect(screen.queryByText("usage.requestNotFound")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "common.retry" }));
    expect(refetch).toHaveBeenCalledTimes(1);
  });

  it("says the request is not found only when the query returned nothing", () => {
    useRequestDetailMock.mockReturnValue({
      data: null,
      isLoading: false,
      error: null,
    });
    render(<RequestDetailPanel requestId="req_1" onClose={vi.fn()} />);

    expect(screen.getByText("usage.requestNotFound")).toBeInTheDocument();
    expect(screen.queryByText("usage.requestLoadFailed")).toBeNull();
  });
});
