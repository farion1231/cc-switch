import React, { StrictMode } from "react";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import {
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import en from "@/i18n/locales/en.json";
import type {
  CodebuddyQuota,
  WorkBuddyCreditExpiry,
  WorkBuddyQuota,
} from "@/lib/api/auth";
import type { Provider } from "@/types";
import CodebuddyAccountQuotaFooter from "@/components/CodebuddyAccountQuotaFooter";
import { WorkBuddyQuotaFooter } from "@/components/providers/WorkBuddyQuotaFooter";
import { workbuddyCardLines } from "@/components/providers/workbuddyQuota";
import { useNow } from "@/components/quota/QuotaLines";
import {
  CodebuddyAccountQuota,
  WorkBuddyAccountQuota,
} from "@/components/settings/auth/AccountQuota";

const mocks = vi.hoisted(() => ({
  useWorkBuddyAccountQuota: vi.fn(),
  useCodebuddyAccountQuota: vi.fn(),
}));

vi.mock("@/components/quota/useQuotaDisplay", () => ({
  useQuotaDisplay: () => "left" as const,
}));

vi.mock("@/components/providers/workbuddyQuota", async (importOriginal) => {
  const actual =
    await importOriginal<
      typeof import("@/components/providers/workbuddyQuota")
    >();
  return {
    ...actual,
    useWorkBuddyAccountQuota: mocks.useWorkBuddyAccountQuota,
  };
});

vi.mock("@/lib/query/subscription", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/lib/query/subscription")>();
  return {
    ...actual,
    useCodebuddyAccountQuota: mocks.useCodebuddyAccountQuota,
  };
});

const START_MS = new Date(2026, 10, 12, 12, 0, 0).getTime();
const DAY_MS = 24 * 60 * 60 * 1000;

const testI18n = createInstance();

beforeAll(async () => {
  await testI18n.use(initReactI18next).init({
    lng: "en",
    fallbackLng: "en",
    resources: { en: { translation: en } },
    interpolation: { escapeValue: false },
  });
});

function renderWithI18n(ui: React.ReactElement) {
  return render(<I18nextProvider i18n={testI18n}>{ui}</I18nextProvider>);
}

function workbuddyQueryResult(quota: WorkBuddyQuota | undefined) {
  return {
    data: quota,
    isFetching: false,
    isError: false,
    error: null,
    refresh: vi.fn(),
    manualIdle: false,
  };
}

function codebuddyQueryResult(quota: CodebuddyQuota | undefined) {
  return {
    data: quota,
    isFetching: false,
    isError: false,
    error: null,
    refresh: vi.fn(),
    manualIdle: false,
  };
}

function workbuddyQuota(
  expiries: number | WorkBuddyCreditExpiry[],
  patch: Partial<WorkBuddyQuota> = {},
): WorkBuddyQuota {
  return {
    snapshot: {
      planName: "Pro",
      isPaid: true,
      total: 1500,
      remaining: 300,
      used: 1200,
      expiries:
        typeof expiries === "number"
          ? [{ credits: 300, expiresAt: expiries }]
          : expiries,
      queriedAt: START_MS,
    },
    current: true,
    unavailable: null,
    error: null,
    ...patch,
  };
}

function codebuddyQuota(
  expiries: number | WorkBuddyCreditExpiry[],
  patch: Partial<CodebuddyQuota> = {},
): CodebuddyQuota {
  return {
    credentialStatus: "valid",
    success: true,
    planName: "Pro",
    isPaid: true,
    enterprise: false,
    unlimited: false,
    total: 1500,
    remaining: 300,
    used: 1200,
    expiries:
      typeof expiries === "number"
        ? [{ credits: 300, expiresAt: expiries }]
        : expiries,
    error: null,
    queriedAt: START_MS,
    ...patch,
  };
}

const workbuddyProvider: Provider = {
  id: "wb-official",
  name: "WorkBuddy Official",
  category: "official",
  settingsConfig: {},
  meta: {
    authBinding: {
      source: "managed_account",
      authProvider: "workbuddy_account",
      accountId: "wb-1",
    },
  },
};

describe("WorkBuddy and CodeBuddy live credit expiry updates", () => {
  beforeEach(() => {
    mocks.useWorkBuddyAccountQuota.mockReset();
    mocks.useCodebuddyAccountQuota.mockReset();
    vi.useFakeTimers();
    vi.setSystemTime(START_MS);
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("drops an expired WorkBuddy Auth Center row as live time advances", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(workbuddyQuota(START_MS + 45_000)),
    );

    renderWithI18n(<WorkBuddyAccountQuota accountId="wb-1" login="alice" />);
    expect(screen.getByText(en.workbuddy.quota.expiry)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(
      screen.queryByText(en.workbuddy.quota.expiry),
    ).not.toBeInTheDocument();
  });

  it("does not flash an already-expired WorkBuddy row after an idle delay", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(undefined),
    );

    const { rerender } = renderWithI18n(
      <WorkBuddyAccountQuota accountId="wb-1" login="alice" />,
    );

    // 10 minutes pass while idle; then quota loads with an entry that already expired at +9m.
    act(() => {
      vi.advanceTimersByTime(10 * 60_000);
    });
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(workbuddyQuota(START_MS + 9 * 60_000)),
    );

    rerender(
      <I18nextProvider i18n={testI18n}>
        <WorkBuddyAccountQuota accountId="wb-1" login="alice" />
      </I18nextProvider>,
    );

    expect(
      screen.queryByText(en.workbuddy.quota.expiry),
    ).not.toBeInTheDocument();
  });

  it("syncs useNow immediately without a stale frame when active flips from false to true", () => {
    const seen: number[] = [];
    function Probe({ active }: { active: boolean }) {
      const now = useNow(active);
      seen.push(now);
      return <span>{now}</span>;
    }

    const { rerender } = render(<Probe active={false} />);
    expect(seen).toEqual([START_MS]);

    act(() => {
      vi.advanceTimersByTime(10 * 60_000);
    });

    rerender(<Probe active />);
    // Even the very first render after flipping active must see the fresh timestamp.
    expect(seen.slice(1).every((ts) => ts === START_MS + 10 * 60_000)).toBe(
      true,
    );
  });

  it("does not trigger an extra re-render on mount when real time advances before effects run", () => {
    let clock = START_MS;
    vi.spyOn(Date, "now").mockImplementation(() => {
      clock += 5;
      return clock;
    });

    let renders = 0;
    function Probe() {
      renders += 1;
      const now = useNow(true);
      return <span>{now}</span>;
    }

    render(<Probe />);
    expect(renders).toBe(1);
  });

  it("stops the expiry interval once all timed credit expiries have passed", () => {
    let renders = 0;
    mocks.useCodebuddyAccountQuota.mockImplementation(() => {
      renders += 1;
      return codebuddyQueryResult(
        codebuddyQuota(START_MS + 45_000, { queriedAt: 0 }),
      );
    });

    renderWithI18n(
      <StrictMode>
        <CodebuddyAccountQuotaFooter accountId="cb-1" />
      </StrictMode>,
    );
    expect(screen.getByText(/300 credits expire/i)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.queryByText(/300 credits expire/i)).not.toBeInTheDocument();

    const rendersAfterExpiry = renders;
    expect(vi.getTimerCount()).toBe(0);
    act(() => {
      vi.advanceTimersByTime(5 * 60_000);
    });
    expect(renders).toBe(rendersAfterExpiry);
  });

  it("drops an expired CodeBuddy Auth Center row as live time advances", () => {
    mocks.useCodebuddyAccountQuota.mockReturnValue(
      codebuddyQueryResult(codebuddyQuota(START_MS + 45_000)),
    );

    renderWithI18n(<CodebuddyAccountQuota accountId="cb-1" login="bob" />);
    expect(screen.getByText(en.workbuddy.quota.expiry)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(
      screen.queryByText(en.workbuddy.quota.expiry),
    ).not.toBeInTheDocument();
  });

  it("turns an expiry row orange when live time crosses the 3-day warning threshold", () => {
    mocks.useCodebuddyAccountQuota.mockReturnValue(
      codebuddyQueryResult(codebuddyQuota(START_MS + 3 * DAY_MS + 45_000)),
    );

    const { container } = renderWithI18n(
      <CodebuddyAccountQuotaFooter accountId="cb-1" />,
    );
    expect(screen.getByText(/300 credits expire Nov 15/i)).toBeInTheDocument();
    expect(container.querySelector(".text-orange-500")).toBeNull();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.getByText("Nov 15")).toHaveClass("text-orange-500");
  });

  it("updates breakdown popover countdowns live and transitions cleanly when the first pack expires", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(
        workbuddyQuota([
          { credits: 100, expiresAt: START_MS + 60 * 60_000 },
          { credits: 200, expiresAt: START_MS + 10 * DAY_MS },
        ]),
      ),
    );

    renderWithI18n(<WorkBuddyAccountQuota accountId="wb-1" login="alice" />);
    fireEvent.click(
      screen.getByRole("button", { name: en.workbuddy.quota.expiryShowAll }),
    );

    const dialog = screen.getByRole("dialog", {
      name: en.workbuddy.quota.expiryTitle,
    });
    expect(within(dialog).getByText("in 1h00m")).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2 * 60_000);
    });
    expect(within(dialog).getByText("in 58m")).toBeInTheDocument();

    // Advance past the first expiry while the popover is still open:
    // the breakdown collapses cleanly to the single remaining expiry row.
    act(() => {
      vi.advanceTimersByTime(58 * 60_000);
    });
    expect(
      screen.queryByRole("dialog", { name: en.workbuddy.quota.expiryTitle }),
    ).not.toBeInTheDocument();
    expect(screen.getByText("Expires Nov 22")).toBeInTheDocument();
    expect(screen.getByText("200")).toBeInTheDocument();
  });

  it("updates WorkBuddyQuotaFooter expiry and stale rows as live time advances", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(
        workbuddyQuota(START_MS + 45_000, { unavailable: "not_running" }),
      ),
    );

    renderWithI18n(<WorkBuddyQuotaFooter provider={workbuddyProvider} />);
    expect(screen.getByText(/300 credits expire/i)).toBeInTheDocument();
    expect(screen.queryByText(/Updated /i)).not.toBeInTheDocument();

    // After expiry passes, the warning expiry line disappears and the stale line takes over.
    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.queryByText(/300 credits expire/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Updated 1 min ago/i)).toBeInTheDocument();
  });

  it("refreshes the WorkBuddyQuotaFooter stale timestamp live without expiries", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(workbuddyQuota([], { unavailable: "not_running" })),
    );

    renderWithI18n(<WorkBuddyQuotaFooter provider={workbuddyProvider} />);
    expect(screen.getByText(/Updated Just now/i)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(2 * 60_000);
    });

    expect(screen.getByText(/Updated 2 min ago/i)).toBeInTheDocument();
  });

  it("drops an expired CodebuddyAccountQuotaFooter row as live time advances", () => {
    mocks.useCodebuddyAccountQuota.mockReturnValue(
      codebuddyQueryResult(codebuddyQuota(START_MS + 45_000)),
    );

    renderWithI18n(<CodebuddyAccountQuotaFooter accountId="cb-1" />);
    expect(screen.getByText(/300 credits expire/i)).toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });

    expect(screen.queryByText(/300 credits expire/i)).not.toBeInTheDocument();
  });

  it("keeps explicit-now date labels deterministic even when wall-clock time is in 2027", () => {
    vi.setSystemTime(new Date(2027, 0, 2, 12, 0, 0));
    const lines = workbuddyCardLines(
      testI18n.t,
      workbuddyQuota([
        { credits: 500, expiresAt: START_MS + 18 * DAY_MS },
        { credits: 1500, expiresAt: START_MS + 30 * DAY_MS },
      ]),
      "en",
      "left",
      START_MS,
    )!;
    expect(lines[1].text).toBe("500 credits expire Nov 30");
    expect(lines[1].breakdown?.items.map((item) => item.label)).toEqual([
      "Nov 30",
      "Dec 12",
    ]);
  });

  it("promotes WorkBuddyQuotaFooter from stale timestamp to warning expiry when crossing the 3-day threshold", () => {
    mocks.useWorkBuddyAccountQuota.mockReturnValue(
      workbuddyQueryResult(
        workbuddyQuota(START_MS + 3 * DAY_MS + 45_000, {
          unavailable: "not_running",
        }),
      ),
    );

    renderWithI18n(<WorkBuddyQuotaFooter provider={workbuddyProvider} />);
    expect(screen.getByText(/Updated Just now/i)).toBeInTheDocument();
    expect(screen.queryByText(/300 credits expire/i)).not.toBeInTheDocument();

    act(() => {
      vi.advanceTimersByTime(60_000);
    });
    expect(screen.getByText(/300 credits expire/i)).toBeInTheDocument();
    expect(screen.getByText("Nov 15")).toHaveClass("text-orange-500");

    // Once the pack expires, the stale timestamp resumes.
    act(() => {
      vi.advanceTimersByTime(3 * DAY_MS);
    });
    expect(screen.queryByText(/300 credits expire/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Updated 3 day ago/i)).toBeInTheDocument();
  });
});
