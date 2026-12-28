import { QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QuotaHistoryPanel } from "@/components/usage/QuotaHistoryPanel";
import { QuotaRecorder } from "@/components/usage/QuotaRecorder";
import {
  appendSample,
  estimateWindow,
  loadHistory,
  saveHistory,
  toSample,
  type HistoryEntry,
} from "@/components/usage/quotaHistory";
import type { SubscriptionQuota } from "@/types/subscription";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({ codex: vi.fn(), claude: vi.fn() }));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: {
    getCodexOauthQuota: mocks.codex,
    getClaudeAccountQuota: mocks.claude,
  },
}));

const now = Date.now();
const reset = now + 86_400_000;
const account = { provider: "codex_oauth", id: "a" } as const;
const entry: HistoryEntry = { ...account, since: now - 5000, samples: [] };
const point = (at: number, weekly: number) => ({
  at,
  weekly,
  reset,
  fiveHour: 50,
});
const quota = (at: number): SubscriptionQuota => ({
  tool: "codex",
  success: true,
  queriedAt: at,
  credentialStatus: "valid",
  credentialMessage: "do not persist",
  error: null,
  extraUsage: null,
  planName: "secret plan",
  tiers: [
    { name: "seven_day_opus", utilization: 2, resetsAt: null },
    {
      name: "seven_day",
      utilization: 20,
      resetsAt: new Date(reset).toISOString(),
    },
    { name: "five_hour", utilization: 50, resetsAt: null },
  ],
});

describe("subscription quota history", () => {
  afterEach(() => vi.useRealTimers());
  it("keeps only valid account percentages and the original sample time", () => {
    const q = quota(now);
    expect(toSample(q)).toEqual(point(now, 80));
    expect(toSample({ ...q, success: false })).toBeNull();
    expect(toSample({ ...q, queriedAt: null })).toBeNull();
    expect(
      toSample({
        ...q,
        tiers: [q.tiers[0], { ...q.tiers[1], utilization: 101 }],
      }),
    ).toBeNull();
    expect(
      toSample({
        ...q,
        tiers: [{ ...q.tiers[1], utilization: 100, resetsAt: null }],
      }),
    ).toEqual({ ...point(now, 0), fiveHour: null, reset: null });
  });

  it("isolates accounts and providers, ignores paused, old and replayed results", () => {
    const p = point(now, 80);
    const all = appendSample(
      [entry, { ...entry, provider: "claude_official" }, { ...entry, id: "b" }],
      account,
      p,
    );
    expect(all.map((e) => e.samples)).toEqual([[p], [], []]);
    expect(appendSample(all, account, p)).toBe(all);
    expect(appendSample(all, account, point(now - 1, 90))).toBe(all);
    expect(
      appendSample([entry], account, point(now - 6000, 90))[0].samples,
    ).toEqual([]);
    expect(
      appendSample([{ ...entry, since: null }], account, p)[0].samples,
    ).toEqual([]);
  });

  it("resumes from local history and prunes old samples", () => {
    saveHistory([
      { ...entry, samples: [point(now - 15 * 86400000, 99), point(now, 80)] },
    ]);
    expect(loadHistory()).toEqual([{ ...entry, samples: [point(now, 80)] }]);
    saveHistory([]);
    expect(loadHistory()).toEqual([]);
  });

  it("restarts after refills and refuses to span a reset, missing data or a tiny drop", () => {
    const a = point(now - 3000, 80);
    const b = point(now - 2000, 60);
    const c = point(now - 1000, 70);
    const d = point(now, 65);
    expect(estimateWindow([a, b, c, d])).toEqual({
      start: c.at,
      end: d.at,
      from: 70,
      to: 65,
      drop: 5,
    });
    expect(estimateWindow([a, b, c])).toBeNull();
    expect(estimateWindow([a, { ...b, weekly: 76 }])).toBeNull();
    expect(estimateWindow([a, { ...b, reset: reset + 1 }])).toBeNull();
    expect(estimateWindow([a, { ...b, reset: null }])).toBeNull();
    expect(estimateWindow([a, { ...b, weekly: null }, d])).toBeNull();
  });

  function setup(manual = false, panel = false) {
    const client = createTestQueryClient();
    client.setDefaultOptions({
      queries: { staleTime: Infinity, retry: false },
    });
    client.setQueryData(["settings"], {
      officialQuotaManualOnly: manual,
      managedApps: ["codex", "claude"],
    });
    for (const provider of ["codex_oauth", "claude_official"]) {
      client.setQueryData(["managed-auth-status", provider], {
        accounts: [
          { id: "a", login: "private@example.org" },
          { id: "b", login: "other" },
        ],
      });
    }
    const view = render(
      <QueryClientProvider client={client}>
        <QuotaRecorder />
        {panel && <QuotaHistoryPanel />}
      </QueryClientProvider>,
    );
    return { client, ...view };
  }

  it("polls only opted-in accounts in the background and stops when usage is disabled", async () => {
    vi.useFakeTimers();
    saveHistory([entry, { ...entry, provider: "claude_official" }]);
    mocks.codex.mockImplementation(async () => quota(Date.now()));
    mocks.claude.mockImplementation(async () => quota(Date.now()));
    const { client } = setup();
    await act(async () => vi.advanceTimersByTimeAsync(10));
    expect(mocks.codex).toHaveBeenCalledWith("a");
    expect(mocks.claude).toHaveBeenCalledWith("a");
    await act(async () => vi.advanceTimersByTimeAsync(900_000));
    expect(mocks.codex).toHaveBeenCalledTimes(2);
    expect(mocks.claude).toHaveBeenCalledTimes(2);
    expect(loadHistory().map((e) => e.samples.length)).toEqual([2, 2]);
    expect(JSON.stringify(loadHistory())).not.toMatch(/secret|private|persist/);
    act(() => {
      client.setQueryData(["settings"], { disabledFeatures: ["usage"] });
    });
    await act(async () => vi.advanceTimersByTimeAsync(10));
    await act(async () => vi.advanceTimersByTimeAsync(900_000));
    expect(mocks.codex).toHaveBeenCalledTimes(2);
    expect(mocks.claude).toHaveBeenCalledTimes(2);
  });

  it("does not poll on startup, for hidden apps, or after account removal", async () => {
    vi.useFakeTimers();
    const idle = setup();
    await act(async () => vi.advanceTimersByTimeAsync(900_000));
    expect(mocks.codex).not.toHaveBeenCalled();
    expect(mocks.claude).not.toHaveBeenCalled();
    idle.unmount();
    saveHistory([entry]);
    mocks.codex.mockImplementation(async () => quota(Date.now()));
    const { client } = setup();
    await act(async () => vi.advanceTimersByTimeAsync(10));
    expect(mocks.codex).toHaveBeenCalledTimes(1);
    act(() => {
      client.setQueryData(["settings"], { visibleApps: { codex: false } });
    });
    await act(async () => vi.advanceTimersByTimeAsync(10));
    await act(async () => vi.advanceTimersByTimeAsync(900_000));
    expect(mocks.codex).toHaveBeenCalledTimes(1);
    act(() => {
      client.setQueryData(["managed-auth-status", "codex_oauth"], {
        accounts: [],
      });
      client.setQueryData(["settings"], { visibleApps: { codex: true } });
    });
    await act(async () => vi.advanceTimersByTimeAsync(10));
    await act(async () => vi.advanceTimersByTimeAsync(900_000));
    expect(mocks.codex).toHaveBeenCalledTimes(1);
  });

  it("honors manual-only mode and records a shared manual refresh after opt-in", async () => {
    const { client } = setup(true, true);
    expect(screen.getByRole("switch")).not.toBeChecked();
    fireEvent.click(screen.getByRole("switch"));
    await waitFor(() => expect(screen.getByRole("switch")).toBeChecked());
    act(() => {
      client.setQueryData(["codex_oauth", "quota", "a"], quota(Date.now()));
    });
    await waitFor(() => expect(loadHistory()[0].samples).toHaveLength(1));
    expect(mocks.codex).not.toHaveBeenCalled();
    expect(mocks.claude).not.toHaveBeenCalled();
  });

  it("estimates weekly tokens from the displayed interval and discards stale input", async () => {
    saveHistory([
      { ...entry, samples: [point(now - 3000, 80), point(now - 2000, 60)] },
    ]);
    const { client } = setup(true, true);
    fireEvent.change(screen.getByRole("textbox"), {
      target: { value: "400000" },
    });
    expect(screen.getByText(/2,000,000 Tokens/)).toBeInTheDocument();
    const latest = quota(now);
    latest.tiers[1].utilization = 45;
    act(() => {
      client.setQueryData(["codex_oauth", "quota", "a"], latest);
    });
    await waitFor(() => expect(screen.getByRole("textbox")).toHaveValue(""));
  });
});
