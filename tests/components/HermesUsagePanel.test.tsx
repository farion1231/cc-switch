import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { http, HttpResponse } from "msw";
import { I18nextProvider } from "react-i18next";
import { afterEach, expect, it, vi } from "vitest";
import { UsageDashboard } from "@/components/usage/UsageDashboard";
import en from "@/i18n/locales/en.json";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

afterEach(() => {
  vi.restoreAllMocks();
});

const cumulativeRow = {
  model: "fixture-model",
  billingProvider: "fixture-provider",
  task: "",
  apiCalls: 7,
  inputTokens: 100,
  outputTokens: 30,
  cacheReadTokens: 50,
  cacheWriteTokens: 20,
  reasoningTokens: 12,
  totalTokens: 200,
  actualCostUsd: 0,
  estimatedCostUsd: 0.0123,
  subscriptionIncluded: false,
};

async function renderDashboard() {
  server.use(
    http.post("http://tauri.local/get_usage_first_date", () =>
      HttpResponse.json(null),
    ),
    http.post("http://tauri.local/get_usage_summary_by_app", () =>
      HttpResponse.json([]),
    ),
    http.post("http://tauri.local/get_usage_trends", () =>
      HttpResponse.json([]),
    ),
    http.post("http://tauri.local/get_request_logs", () =>
      HttpResponse.json({ data: [], total: 0, page: 0, pageSize: 20 }),
    ),
    http.post("http://tauri.local/get_provider_stats", () =>
      HttpResponse.json([]),
    ),
    http.post("http://tauri.local/get_model_stats", () =>
      HttpResponse.json([]),
    ),
  );
  const i18n = createInstance();
  await i18n.init({ lng: "en", resources: { en: { translation: en } } });
  const queryClient = createTestQueryClient();
  render(
    <QueryClientProvider client={queryClient}>
      <I18nextProvider i18n={i18n}>
        <UsageDashboard sessionAutoSyncEnabled={false} />
      </I18nextProvider>
    </QueryClientProvider>,
  );
  return queryClient;
}

type User = ReturnType<typeof userEvent.setup>;

// The shared menu trigger ignores reopens during its 200 ms close animation.
const finishMenuClose = () =>
  new Promise((resolve) => setTimeout(resolve, 220));

async function pickProfile(user: User, name: string) {
  await user.click(screen.getByRole("button", { name: /^Profile:/ }));
  await user.click(await screen.findByRole("menuitem", { name }));
  await finishMenuClose();
}

async function pickScope(user: User, provider: RegExp, model?: RegExp) {
  const filters = document.querySelector(
    '[data-tour="usage-filters"]',
  ) as HTMLElement;
  await user.click(within(filters).getByRole("button", { name: / \/ / }));
  const providerItem = await screen.findByRole("menuitem", { name: provider });
  if (!model) {
    await user.click(providerItem);
    await finishMenuClose();
    return;
  }
  providerItem.focus();
  fireEvent.keyDown(providerItem, { key: "ArrowRight" });
  await user.click(await screen.findByRole("menuitem", { name: model }));
  await finishMenuClose();
}

const cumulative = () => screen.getByRole("table", { name: "Hermes usage" });
const trendName = "Daily tokens (log-assisted)";
const reloadTrend = (user: User) =>
  user.click(screen.getByRole("button", { name: "Read trend again" }));

it("opens Hermes in the dashboard app filter and switches profiles", async () => {
  const user = userEvent.setup();
  const row = cumulativeRow;
  let reads = 0;
  let workReads = 0;
  const dailyReads: unknown[] = [];
  server.use(
    http.post(
      "http://tauri.local/get_hermes_daily_usage",
      async ({ request }) => {
        const body = (await request.json()) as {
          profile: string | null;
          allProfiles: boolean;
        };
        dailyReads.push(body.profile);
        if (body.profile === "work") {
          workReads += 1;
          if (workReads === 3)
            return HttpResponse.json([{ name: "work", usage: null }]);
          return HttpResponse.json([
            {
              name: "work",
              usage: {
                days: [],
                sources: [
                  {
                    model: "work-model",
                    billingProvider: "work-provider",
                    totalTokens: 200,
                  },
                ],
                logs: workReads === 1 ? "missing" : "limited",
              },
            },
          ]);
        }
        const source = {
          model: row.model,
          billingProvider: row.billingProvider,
          totalTokens: 200,
        };
        return HttpResponse.json([
          {
            name: null,
            usage: {
              days: [
                {
                  date: "2026-12-10",
                  models: [{ ...source, totalTokens: 30 }],
                  totalTokens: 30,
                },
                {
                  date: "2026-12-12",
                  models: [{ ...source, totalTokens: 120 }],
                  totalTokens: 120,
                },
              ],
              sources: [source],
              logs: "scanned",
            },
          },
        ]);
      },
    ),
    http.post("http://tauri.local/get_hermes_usage", () => {
      reads += 1;
      if (reads > 1) return HttpResponse.json([]);
      return HttpResponse.json([
        { name: null, rows: [row] },
        {
          name: "work",
          rows: [
            {
              ...row,
              model: "work-model",
              billingProvider: "work-provider",
              task: "vision",
              actualCostUsd: null,
              estimatedCostUsd: null,
              subscriptionIncluded: true,
            },
          ],
        },
        { name: "empty", rows: [] },
        { name: "old", rows: null },
      ]);
    }),
  );
  await renderDashboard();

  expect(await screen.findByText(en.usage.empty.title)).toBeVisible();
  expect(reads).toBe(0);
  const apps = screen.getByRole("group", { name: en.usage.appFilter.label });
  expect(
    screen.queryByRole("button", { name: "Hermes usage" }),
  ).not.toBeInTheDocument();
  await user.click(within(apps).getByRole("button", { name: "Hermes" }));
  expect(within(apps).getByRole("button", { name: "Hermes" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await screen.findByRole("table", { name: "Hermes usage" });
  const overview = screen.getByRole("region", { name: "Cumulative overview" });
  expect(within(overview).getByText("400")).toBeVisible();
  expect(screen.getByRole("banner")).toContainElement(
    screen.getByRole("button", { name: "Refresh Hermes usage" }),
  );
  const filters = document.querySelector(
    '[data-tour="usage-filters"]',
  ) as HTMLElement;
  expect(
    within(filters).getByRole("button", { name: "Billing provider / Model" }),
  ).toBeVisible();
  expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  expect(within(overview).queryByText("Reasoning")).not.toBeInTheDocument();
  await user.click(
    within(overview).getByRole("button", { name: en.usage.metrics.more }),
  );
  expect(within(overview).getByText("Reasoning")).toBeVisible();
  expect(screen.getByText("Reads local Hermes logs on demand.")).toBeVisible();
  expect(
    screen.getByRole("button", { name: "View daily trend" }),
  ).toBeVisible();
  expect(within(cumulative()).getAllByRole("columnheader")).toHaveLength(4);
  await pickScope(user, /^work-provider/);
  expect(within(overview).getByText("200")).toBeVisible();
  expect(
    within(cumulative()).queryByText("fixture-model"),
  ).not.toBeInTheDocument();
  await pickScope(user, new RegExp(`^${en.usage.providerFilter.all}`));
  await pickProfile(user, "Default");
  const table = cumulative();
  expect(
    within(table).queryByText("fixture-provider", { exact: false }),
  ).not.toBeInTheDocument();
  await user.click(
    within(table).getByRole("button", { name: "fixture-model" }),
  );
  expect(within(table).getByText(/fixture-provider.*Main/)).toBeVisible();
  expect(within(table).getByText("7")).toBeVisible();
  expect(within(table).getByText("200")).toBeVisible();
  expect(within(table).getByText("12")).toBeVisible();
  const costCell = within(table).getByText("$0.0123").closest("td")!;
  expect(within(costCell).getByText("Estimated:")).toBeVisible();
  expect(within(costCell).getByText("Hermes-reported:")).toBeVisible();
  expect(within(costCell).getByText("$0.00")).toBeVisible();
  expect(dailyReads).toEqual([]);
  const loadDaily = () =>
    user.click(screen.getByRole("button", { name: "View daily trend" }));
  await loadDaily();
  const daily = await screen.findByRole("table", {
    name: "Daily tokens (log-assisted)",
  });
  expect(within(daily).getByText("2026-12-12")).toBeVisible();
  expect(within(daily).getByText("120")).toBeVisible();
  expect(
    screen.getByRole("img", { name: "Attributed token trend" }),
  ).toBeVisible();
  expect(within(daily).queryByText("2026-12-11")).not.toBeInTheDocument();
  await user.type(screen.getByLabelText("From date"), "2026-12-11");
  expect(within(daily).queryByText("2026-12-10")).not.toBeInTheDocument();
  expect(
    screen.getByText("All-time date coverage: 150 / 200 tokens"),
  ).toBeVisible();
  expect(screen.getByText("Attributed in range: 120")).toBeVisible();
  expect(screen.getByText("Unassigned tokens: 50")).toBeVisible();
  expect(dailyReads).toEqual([null]);

  expect(table).not.toBeInTheDocument();
  const chart = screen.getByRole("img", { name: "Attributed token trend" });
  expect(
    chart.compareDocumentPosition(daily) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  await user.click(screen.getByRole("tab", { name: "Cumulative models" }));
  expect(daily).not.toBeInTheDocument();
  expect(cumulative()).toBeVisible();
  expect(chart).toBeVisible();
  await user.click(screen.getByRole("tab", { name: "Daily details" }));
  expect(
    within(screen.getByRole("table", { name: trendName })).getByText("120"),
  ).toBeVisible();

  await pickProfile(user, "work");
  expect(
    within(cumulative()).queryByText("fixture-model"),
  ).not.toBeInTheDocument();
  await user.click(
    within(cumulative()).getByRole("button", { name: "work-model" }),
  );
  expect(
    within(cumulative()).getByText(/work-provider.*Auxiliary: vision/),
  ).toBeVisible();
  expect(within(cumulative()).getByText("Subscription included")).toBeVisible();
  expect(
    screen.queryByRole("table", { name: trendName }),
  ).not.toBeInTheDocument();
  expect(dailyReads).toEqual([null]);
  await loadDaily();
  expect(
    await screen.findByText("No readable agent logs were found."),
  ).toBeVisible();
  expect(screen.getByText("Unassigned tokens: 200")).toBeVisible();
  expect(dailyReads).toEqual([null, "work"]);
  await reloadTrend(user);
  await screen.findByText("No usage records could be matched to a day.");
  expect(
    screen.getByText("Only part of the available logs could be read."),
  ).not.toBeVisible();
  await user.click(screen.getByText("Unassigned tokens: 200"));
  expect(
    screen.getByText("Only part of the available logs could be read."),
  ).toBeVisible();
  await reloadTrend(user);
  expect(
    await screen.findByText(
      "Daily token usage is unavailable. Cumulative usage is unaffected.",
    ),
  ).toBeVisible();
  expect(within(cumulative()).getByText("work-model")).toBeVisible();

  await pickProfile(user, "empty");
  expect(
    screen.getByText("No recorded model usage in this profile."),
  ).toBeVisible();
  await pickProfile(user, "old");
  expect(screen.getByRole("alert")).toHaveTextContent(
    "unreadable or uses an unsupported schema",
  );
  expect(
    screen.queryByRole("button", { name: "View daily trend" }),
  ).not.toBeInTheDocument();
  await user.click(
    screen.getByRole("button", { name: "Refresh Hermes usage" }),
  );
  expect(
    await screen.findByText("No Hermes profile database found."),
  ).toBeVisible();
  expect(reads).toBe(2);
  expect(dailyReads).toEqual([null, "work", "work", "work"]);
  await user.click(
    within(apps).getByRole("button", { name: en.usage.appFilter.all }),
  );
  expect(
    screen.queryByText("No Hermes profile database found."),
  ).not.toBeInTheDocument();
  expect(await screen.findByText(en.usage.empty.title)).toBeVisible();
});

it("filters same-name models across providers and discards a pending read after switching profile or refreshing", async () => {
  const user = userEvent.setup();
  // jsdom cannot measure the responsive chart; leave Recharts itself unmocked.
  const measure = HTMLElement.prototype.getBoundingClientRect;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      return this.classList.contains("recharts-responsive-container")
        ? new DOMRect(0, 0, 600, 180)
        : measure.call(this);
    },
  );
  const { model, billingProvider, totalTokens } = cumulativeRow;
  const direct = { model, billingProvider, totalTokens };
  const relay = { ...direct, billingProvider: "relay" };
  const second = { ...relay, model: "second-model" };
  const fixture = (sources: (typeof direct)[], models: (typeof direct)[]) => ({
    sources,
    days: [{ date: "2026-12-12", models }],
    logs: "scanned",
  });
  const root = {
    name: null,
    usage: fixture([direct], [{ ...direct, totalTokens: 100 }]),
  };
  const profile = {
    name: "work",
    usage: fixture(
      [direct, relay, second],
      [
        { ...direct, totalTokens: 50 },
        { ...relay, totalTokens: 70 },
        { ...second, totalTokens: 80 },
      ],
    ),
  };
  const requests: unknown[] = [];
  const gates: (() => void)[] = [];
  server.use(
    http.post("http://tauri.local/get_hermes_usage", () =>
      HttpResponse.json([
        { name: null, rows: [cumulativeRow] },
        {
          name: "work",
          rows: [
            cumulativeRow,
            ...[relay, second].map((source) => ({
              ...cumulativeRow,
              ...source,
            })),
          ],
        },
        { name: "unavailable", rows: null },
      ]),
    ),
    http.post(
      "http://tauri.local/get_hermes_daily_usage",
      async ({ request }) => {
        const body = (await request.json()) as {
          allProfiles: boolean;
          profile: string | null;
        };
        requests.push(body);
        if (requests.length > 1)
          await new Promise<void>((resolve) => gates.push(resolve));
        return HttpResponse.json(
          body.allProfiles
            ? [
                root,
                profile,
                { name: "unavailable", usage: null },
                { name: "daily-only-miss", usage: null },
              ]
            : [profile],
        );
      },
    ),
  );
  const queryClient = await renderDashboard();
  await user.click(screen.getByRole("button", { name: "Hermes" }));
  const load = () =>
    user.click(screen.getByRole("button", { name: "View daily trend" }));
  await screen.findByRole("button", { name: "View daily trend" });
  expect(requests).toEqual([]);
  await load();
  expect(
    await screen.findByText("All-time date coverage: 300 / 800 tokens"),
  ).toBeVisible();
  const trend = screen.getByRole("table", {
    name: "Daily tokens (log-assisted)",
  });
  expect(within(trend).getAllByRole("row")).toHaveLength(4);
  expect(within(trend).getByText("150")).toBeVisible();
  expect(
    screen
      .getByRole("img", { name: "Attributed token trend" })
      .querySelectorAll(".recharts-bar-rectangle"),
  ).toHaveLength(1);
  const partial = screen
    .getByText("Unavailable profiles omitted:")
    .closest('[role="status"]')!;
  expect(partial).toHaveTextContent("Cumulative: 1");
  expect(partial).toHaveTextContent("Daily: 2");
  await user.click(screen.getByRole("tab", { name: "Cumulative models" }));
  const modelRows = within(cumulative()).getAllByRole("button", {
    name: new RegExp(model),
  });
  expect(modelRows).toHaveLength(2);
  expect(modelRows.map((button) => button.textContent)).toEqual(
    expect.arrayContaining([
      expect.stringContaining(billingProvider),
      expect.stringContaining("relay"),
    ]),
  );
  await user.click(screen.getByRole("tab", { name: "Daily details" }));
  await pickScope(user, /^relay/);
  expect(
    screen.getByText("All-time date coverage: 150 / 400 tokens"),
  ).toBeVisible();
  await pickScope(user, /^relay/, new RegExp(`^${model}`));
  expect(
    screen.getByText("All-time date coverage: 70 / 200 tokens"),
  ).toBeVisible();
  expect(
    within(screen.getByRole("table", { name: trendName })).queryByText(
      "second-model",
    ),
  ).not.toBeInTheDocument();
  expect(requests).toEqual([{ allProfiles: true, profile: null }]);

  const pending = () => queryClient.isMutating();
  await reloadTrend(user);
  await waitFor(() => expect(gates).toHaveLength(1));
  await pickProfile(user, "work");
  await act(async () => gates[0]());
  await waitFor(() => expect(pending()).toBe(0));
  expect(
    screen.queryByRole("table", { name: "Daily tokens (log-assisted)" }),
  ).not.toBeInTheDocument();

  await load();
  await waitFor(() => expect(gates).toHaveLength(2));
  expect(requests[2]).toEqual({ allProfiles: false, profile: "work" });
  await user.click(
    screen.getByRole("button", { name: "Refresh Hermes usage" }),
  );
  await act(async () => gates[1]());
  await waitFor(() => expect(pending()).toBe(0));
  expect(
    screen.queryByRole("table", { name: "Daily tokens (log-assisted)" }),
  ).not.toBeInTheDocument();
  expect(
    screen.getByRole("button", { name: "View daily trend" }),
  ).toBeEnabled();
});
it("does not show a Profile switcher for a single database or turn unknown or subscription cost into zero", async () => {
  server.use(
    http.post("http://tauri.local/get_hermes_usage", () =>
      HttpResponse.json([
        {
          name: null,
          rows: [
            { ...cumulativeRow, actualCostUsd: null, estimatedCostUsd: null },
            {
              ...cumulativeRow,
              model: "subscription-model",
              actualCostUsd: null,
              estimatedCostUsd: null,
              subscriptionIncluded: true,
            },
          ],
        },
      ]),
    ),
  );
  const user = userEvent.setup();
  await renderDashboard();
  await user.click(screen.getByRole("button", { name: "Hermes" }));
  const overview = await screen.findByRole("region", {
    name: "Cumulative overview",
  });
  expect(
    screen.queryByRole("button", { name: /^Profile:/ }),
  ).not.toBeInTheDocument();
  expect(within(overview).getByText("—")).toBeVisible();
  expect(within(overview).queryByText("$0.00")).not.toBeInTheDocument();
  expect(within(cumulative()).getByText("Subscription included")).toBeVisible();
});
