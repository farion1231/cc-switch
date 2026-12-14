import { useState } from "react";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { UsageDisplaySection } from "@/components/usage/UsageDisplaySection";
import type { FetchedExchangeRates, UsageDisplaySettings } from "@/types";

const fetchExchangeRatesMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api", () => ({
  usageApi: { fetchExchangeRates: fetchExchangeRatesMock },
}));

const pickCurrency = async (
  user: ReturnType<typeof userEvent.setup>,
  code: string,
) => {
  await user.click(
    screen.getByRole("combobox", { name: "usage.display.currency" }),
  );
  await user.click(
    await screen.findByRole("option", { name: new RegExp(`^${code}`) }),
  );
};

describe("UsageDisplaySection", () => {
  // jsdom 没有 scrollIntoView，下拉打开时会调
  beforeAll(() => {
    Element.prototype.scrollIntoView = vi.fn();
  });

  beforeEach(() => {
    // 默认让取汇率的请求一直挂着：不相干的用例不需要异步保存
    fetchExchangeRatesMock.mockReset();
    fetchExchangeRatesMock.mockReturnValue(new Promise(() => {}));
  });

  it("offers every display currency and hides the rate while showing USD", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<UsageDisplaySection value={undefined} onChange={onChange} />);

    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    await user.click(
      screen.getByRole("combobox", { name: "usage.display.currency" }),
    );
    const options = await screen.findAllByRole("option");
    expect(options.map((o) => o.textContent?.slice(0, 3))).toEqual([
      "USD",
      "CNY",
      "EUR",
      "JPY",
      "TWD",
      "TRY",
      "KRW",
      "THB",
    ]);
    await user.keyboard("{Escape}");

    await pickCurrency(user, "JPY");
    expect(onChange).toHaveBeenCalledWith({ currency: "JPY" });
    // 预置汇率：用户没填过时从这里起步
    expect(screen.getByRole("textbox")).toHaveValue("158");
  });

  it("selects won and saves its rate without losing other currency rates", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    const { rerender } = render(
      <UsageDisplaySection
        value={{ currency: "USD", exchangeRates: { CNY: 7 } }}
        onChange={onChange}
      />,
    );
    await pickCurrency(user, "KRW");
    expect(onChange).toHaveBeenCalledWith({
      currency: "KRW",
      exchangeRates: { CNY: 7 },
    });
    rerender(
      <UsageDisplaySection
        value={{ currency: "KRW", exchangeRates: { CNY: 7 } }}
        onChange={onChange}
      />,
    );
    const input = screen.getByRole("textbox");
    expect(input).toHaveValue("1325");
    await user.clear(input);
    await user.type(input, "1400{Enter}");
    expect(onChange).toHaveBeenLastCalledWith({
      currency: "KRW",
      exchangeRates: { CNY: 7, KRW: 1400 },
    });
  });

  it("rejects a bad rate and keeps the rates of other currencies", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          exchangeRates: { CNY: 7, EUR: 0.9 },
          rateSource: "manual",
        }}
        onChange={onChange}
      />,
    );
    const input = screen.getByRole("textbox");
    expect(input).toHaveValue("7");

    await user.clear(input);
    await user.type(input, "0{Enter}");
    expect(screen.getByText("usage.display.rateInvalid")).toBeInTheDocument();
    expect(input).toHaveAttribute("aria-invalid", "true");
    expect(onChange).not.toHaveBeenCalled();

    await user.clear(input);
    await user.type(input, "7.25{Enter}");
    expect(onChange).toHaveBeenCalledWith({
      currency: "CNY",
      rateSource: "manual",
      exchangeRates: { CNY: 7.25, EUR: 0.9 },
    });
  });

  it("switches the rate box to the rate saved for the picked currency", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          exchangeRates: { CNY: 7, EUR: 0.9 },
          rateSource: "manual",
        }}
        onChange={onChange}
      />,
    );
    await pickCurrency(user, "EUR");
    expect(screen.getByRole("textbox")).toHaveValue("0.9");
  });

  it("shows the fetched rate read-only while the source is automatic", () => {
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "auto",
          autoExchangeRates: { CNY: 6.9 },
          exchangeRates: { CNY: 7.1 },
        }}
        onChange={vi.fn()}
      />,
    );
    const input = screen.getByRole("textbox");
    expect(input).toHaveValue("6.9");
    expect(input).toHaveAttribute("readonly");
    expect(
      screen.getByRole("combobox", { name: "usage.display.rateSource" }),
    ).toHaveTextContent("usage.display.rateSources.auto");
  });

  it("keeps the currency picked while a rate refresh is in flight", async () => {
    const user = userEvent.setup();
    let resolveFetch!: (value: FetchedExchangeRates) => void;
    fetchExchangeRatesMock.mockReturnValueOnce(
      new Promise<FetchedExchangeRates>((resolve) => {
        resolveFetch = resolve;
      }),
    );

    const saved: Array<UsageDisplaySettings | undefined> = [];
    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings | undefined>({
        rateSource: "auto",
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={async (next) => {
            saved.push(next);
            setValue(next);
            return true;
          }}
        />
      );
    };
    render(<Harness />);

    await pickCurrency(user, "CNY");
    await waitFor(() =>
      expect(fetchExchangeRatesMock).toHaveBeenCalledTimes(1),
    );
    // 请求在切币种之后才回来：保存时不能把币种写回切换前的值
    await act(async () => {
      resolveFetch({
        rates: { CNY: 6.9 },
        fetchedAt: 1_700_000_000_000,
        source: "open.er-api.com",
      });
    });

    const last = saved.at(-1);
    expect(last?.currency).toBe("CNY");
    expect(last?.autoExchangeRates?.CNY).toBe(6.9);
  });

  it("keeps settings changed while a rate refresh is in flight", async () => {
    const user = userEvent.setup();
    let resolveFetch!: (value: FetchedExchangeRates) => void;
    fetchExchangeRatesMock.mockReturnValueOnce(
      new Promise<FetchedExchangeRates>((resolve) => {
        resolveFetch = resolve;
      }),
    );

    // 模拟 UsagePage 的 autoSaveSettings：用它闭包里的整份设置合并保存。
    // 请求在途时改了刷新间隔，汇率回来后不能把间隔改回去。
    const saved: Array<{ usage: UsageDisplaySettings; refreshMs: number }> = [];
    const Harness = () => {
      const [usage, setUsage] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "auto",
      });
      const [refreshMs, setRefreshMs] = useState(60_000);
      const captured = { usage, refreshMs };
      return (
        <>
          <UsageDisplaySection
            value={usage}
            onChange={async (next) => {
              saved.push({ usage: next, refreshMs: captured.refreshMs });
              setUsage(next);
              setRefreshMs(captured.refreshMs);
              return true;
            }}
          />
          <button type="button" onClick={() => setRefreshMs(120_000)}>
            change refresh
          </button>
        </>
      );
    };
    render(<Harness />);

    await user.click(
      screen.getByRole("button", { name: "usage.display.rateRefresh" }),
    );
    await waitFor(() =>
      expect(fetchExchangeRatesMock).toHaveBeenCalledTimes(1),
    );
    await user.click(screen.getByRole("button", { name: "change refresh" }));
    await act(async () => {
      resolveFetch({
        rates: { CNY: 6.9 },
        fetchedAt: 1_700_000_000_000,
        source: "open.er-api.com",
      });
    });

    const last = saved.at(-1);
    expect(last?.refreshMs).toBe(120_000);
    expect(last?.usage.autoExchangeRates?.CNY).toBe(6.9);
    expect(last?.usage.rateProvider).toBe("open.er-api.com");
  });

  it("drops a fetched rate when the page was left meanwhile", async () => {
    const user = userEvent.setup();
    let resolveFetch!: (value: FetchedExchangeRates) => void;
    fetchExchangeRatesMock.mockReturnValueOnce(
      new Promise<FetchedExchangeRates>((resolve) => {
        resolveFetch = resolve;
      }),
    );
    const onChange = vi.fn();
    const { unmount } = render(
      <UsageDisplaySection
        value={{ currency: "CNY", rateSource: "auto" }}
        onChange={onChange}
      />,
    );

    await user.click(
      screen.getByRole("button", { name: "usage.display.rateRefresh" }),
    );
    await waitFor(() =>
      expect(fetchExchangeRatesMock).toHaveBeenCalledTimes(1),
    );
    unmount();
    await act(async () => {
      resolveFetch({
        rates: { CNY: 6.9 },
        fetchedAt: 1_700_000_000_000,
        source: "open.er-api.com",
      });
    });

    expect(onChange).not.toHaveBeenCalled();
  });

  it("credits the provider of the automatic rates", () => {
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "auto",
          autoExchangeRates: { CNY: 6.9 },
          rateProvider: "floatrates.com",
        }}
        onChange={vi.fn()}
      />,
    );
    // 备用源署它自己的名字；主源（open.er-api.com）的署名由条款要求
    expect(
      screen.getByRole("link", { name: "usage.display.rateAttribution" }),
    ).toHaveAttribute("href", "https://www.floatrates.com/");
  });

  it("does not write the preset rate when it was left unchanged", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <UsageDisplaySection value={{ currency: "TWD" }} onChange={onChange} />,
    );
    await user.type(screen.getByRole("textbox"), "{Enter}");
    expect(onChange).not.toHaveBeenCalled();
  });

  it("picks up to two items for the sidebar Today label", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <UsageDisplaySection value={{ currency: "CNY" }} onChange={onChange} />,
    );
    const trigger = screen.getByRole("button", {
      name: /^usage\.display\.sidebarToday:/,
    });
    expect(trigger).toHaveTextContent("usage.display.sidebarTodayItems.cost");

    const item = (key: string) =>
      screen.getByRole("menuitemcheckbox", {
        name: `usage.display.sidebarTodayItems.${key}`,
      });
    await user.click(trigger);
    expect(
      await screen.findByText("usage.display.sidebarTodayLimit"),
    ).toBeInTheDocument();
    expect(item("cost")).toHaveAttribute("aria-checked", "true");

    // 勾的先后不影响顺序：按菜单顺序存
    await user.click(item("hitRate"));
    expect(onChange).toHaveBeenLastCalledWith({
      currency: "CNY",
      sidebarTodayItems: ["cost", "hitRate"],
    });
    expect(trigger).toHaveTextContent(
      "usage.display.sidebarTodayItems.cost + usage.display.sidebarTodayItems.hitRate",
    );

    // 勾满两项：没勾的灰掉，点了也不变
    expect(item("requests")).toHaveAttribute("aria-disabled", "true");
    expect(item("tokens")).toHaveAttribute("aria-disabled", "true");
    await user.click(item("requests"));
    expect(onChange).toHaveBeenCalledTimes(1);

    // 去掉一项后其余的又能勾；全去掉＝不显示，存空列表
    await user.click(item("cost"));
    expect(onChange).toHaveBeenLastCalledWith({
      currency: "CNY",
      sidebarTodayItems: ["hitRate"],
    });
    expect(item("requests")).not.toHaveAttribute("aria-disabled");
    await user.click(item("hitRate"));
    expect(onChange).toHaveBeenLastCalledWith({
      currency: "CNY",
      sidebarTodayItems: [],
    });
    expect(trigger).toHaveTextContent("usage.display.sidebarTodayItems.none");
  });

  it("picks the trend chart style and keeps the other display settings", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(
      <UsageDisplaySection value={{ currency: "CNY" }} onChange={onChange} />,
    );
    const trigger = screen.getByRole("combobox", {
      name: "usage.display.trendChartType",
    });
    // 没设置过按柱形图
    expect(trigger).toHaveTextContent("usage.display.trendChartTypes.bar");

    await user.click(trigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.trendChartTypes.area",
      }),
    );
    expect(onChange).toHaveBeenCalledWith({
      currency: "CNY",
      trendChartType: "area",
    });
    expect(trigger).toHaveTextContent("usage.display.trendChartTypes.area");
  });

  it("keeps the newer currency when an earlier save fails", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (ok: boolean) => void;
    }> = [];

    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "USD",
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (ok) => {
                  if (ok) setValue(next);
                  resolve(ok);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    await pickCurrency(user, "CNY");
    await pickCurrency(user, "EUR");
    expect(pending).toHaveLength(1);

    // CNY 保存失败后，排队的 EUR 保存仍保留用户最后的选择。
    await act(async () => {
      pending[0].resolve(false);
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    const trigger = screen.getByRole("combobox", {
      name: "usage.display.currency",
    });
    expect(trigger).toHaveTextContent(/^EUR/);

    await act(async () => {
      pending[1].resolve(true);
    });
    expect(trigger).toHaveTextContent(/^EUR/);
  });

  it("rolls back to the latest successfully saved currency", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    render(
      <UsageDisplaySection
        value={{ currency: "USD" }}
        onChange={(next) =>
          new Promise<boolean>((resolve) => {
            pending.push({ next, resolve });
          })
        }
      />,
    );

    await pickCurrency(user, "CNY");
    await act(async () => pending[0].resolve(true));
    await pickCurrency(user, "EUR");
    await act(async () => pending[1].resolve(false));

    expect(
      screen.getByRole("combobox", { name: "usage.display.currency" }),
    ).toHaveTextContent(/^CNY/);
  });

  it("keeps newer sidebar Today items when an earlier save fails", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (ok: boolean) => void;
    }> = [];

    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        sidebarTodayItems: ["cost"],
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (ok) => {
                  if (ok) setValue(next);
                  resolve(ok);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const trigger = screen.getByRole("button", {
      name: /^usage\.display\.sidebarToday:/,
    });
    const item = (key: string) =>
      screen.getByRole("menuitemcheckbox", {
        name: `usage.display.sidebarTodayItems.${key}`,
      });

    await user.click(trigger);
    await user.click(item("hitRate"));
    await user.click(item("cost"));
    expect(pending).toHaveLength(1);

    // 较早的保存失败后，排队的最新选择仍会落盘。
    await act(async () => {
      pending[0].resolve(false);
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].next.sidebarTodayItems).toEqual(["hitRate"]);
    await act(async () => pending[1].resolve(true));
    expect(trigger).toHaveTextContent(
      "usage.display.sidebarTodayItems.hitRate",
    );
  });

  it("preserves an earlier display change when another field saves before it returns", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        sidebarTodayItems: ["cost"],
        trendChartType: "bar",
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (saved) => {
                  if (saved) setValue(next);
                  resolve(saved);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    await user.click(
      screen.getByRole("button", {
        name: /^usage\.display\.sidebarToday:/,
      }),
    );
    await user.click(
      screen.getByRole("menuitemcheckbox", {
        name: "usage.display.sidebarTodayItems.hitRate",
      }),
    );
    await user.keyboard("{Escape}");

    const chartTrigger = screen.getByRole("combobox", {
      name: "usage.display.trendChartType",
    });
    await user.click(chartTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.trendChartTypes.area",
      }),
    );

    if (pending.length === 1) {
      await act(async () => pending[0].resolve(true));
      await waitFor(() => expect(pending).toHaveLength(2));
    }

    expect(pending[1].next.sidebarTodayItems).toEqual(
      pending[0].next.sidebarTodayItems,
    );
    await act(async () => pending[1].resolve(true));
  });

  it("keeps the newer rate source and trend chart type when an earlier save fails", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (ok: boolean) => void;
    }> = [];

    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        trendChartType: "bar",
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (ok) => {
                  if (ok) setValue(next);
                  resolve(ok);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const rateSourceTrigger = screen.getByRole("combobox", {
      name: "usage.display.rateSource",
    });
    await user.click(rateSourceTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.auto",
      }),
    );
    await user.click(rateSourceTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.manual",
      }),
    );
    await user.click(rateSourceTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.auto",
      }),
    );
    expect(pending).toHaveLength(1);

    // 自动、手动、自动的快速切换按顺序保存，旧失败不能回滚最后的自动选择。
    await act(async () => pending[0].resolve(false));
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => pending[1].resolve(false));
    await waitFor(() => expect(pending).toHaveLength(3));
    await act(async () => pending[2].resolve(true));
    expect(rateSourceTrigger).toHaveTextContent(
      "usage.display.rateSources.auto",
    );

    const chartTrigger = screen.getByRole("combobox", {
      name: "usage.display.trendChartType",
    });
    await user.click(chartTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.trendChartTypes.area",
      }),
    );
    await user.click(chartTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.trendChartTypes.bar",
      }),
    );
    await user.click(chartTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.trendChartTypes.area",
      }),
    );
    expect(pending).toHaveLength(4);

    await act(async () => pending[3].resolve(false));
    await waitFor(() => expect(pending).toHaveLength(5));
    await act(async () => pending[4].resolve(false));
    await waitFor(() => expect(pending).toHaveLength(6));
    await act(async () => pending[5].resolve(true));
    expect(chartTrigger).toHaveTextContent(
      "usage.display.trendChartTypes.area",
    );
  });

  it("replaces an invalid manual draft when switching to automatic rates", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn().mockResolvedValue(true);
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
          autoExchangeRates: { CNY: 7.1 },
        }}
        onChange={onChange}
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "abc");
    await user.tab();
    expect(input).toHaveValue("abc");
    expect(input).toHaveAttribute("aria-invalid", "true");

    const sourceTrigger = screen.getByRole("combobox", {
      name: "usage.display.rateSource",
    });
    await user.click(sourceTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.auto",
      }),
    );

    expect(input).toHaveValue("7.1");
    expect(input).toHaveAttribute("readonly");
    expect(input).not.toHaveAttribute("aria-invalid", "true");
  });

  it("clears an invalid draft when both rate sources have the same rate", async () => {
    const user = userEvent.setup();
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
          autoExchangeRates: { CNY: 7 },
        }}
        onChange={vi.fn().mockResolvedValue(true)}
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "abc");
    await user.tab();

    const sourceTrigger = screen.getByRole("combobox", {
      name: "usage.display.rateSource",
    });
    await user.click(sourceTrigger);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.auto",
      }),
    );

    expect(input).toHaveValue("7");
    expect(input).toHaveAttribute("readonly");
    expect(input).not.toHaveAttribute("aria-invalid", "true");
  });

  it("shows the automatic rate when switching sources during a manual save", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        exchangeRates: { CNY: 7 },
        autoExchangeRates: { CNY: 7.1 },
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (saved) => {
                  if (saved) setValue(next);
                  resolve(saved);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5");

    const sourceTrigger = screen.getByRole("combobox", {
      name: "usage.display.rateSource",
    });
    await user.click(sourceTrigger);
    expect(pending).toHaveLength(1);
    await user.click(
      await screen.findByRole("option", {
        name: "usage.display.rateSources.auto",
      }),
    );

    expect(input).toHaveValue("7.1");
    expect(input).toHaveAttribute("readonly");

    await act(async () => pending[0].resolve(true));
    await waitFor(() => expect(pending).toHaveLength(2));
    await act(async () => pending[1].resolve(true));
    expect(input).toHaveValue("7.1");
  });

  it("reverts the manual rate draft when saving fails", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn().mockResolvedValue(false);
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
        }}
        onChange={onChange}
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");

    expect(onChange).toHaveBeenCalledWith({
      currency: "CNY",
      rateSource: "manual",
      exchangeRates: { CNY: 7.5 },
    });
    await waitFor(() => expect(input).toHaveValue("7"));
  });

  it("reverts a failed rate edit to the latest successful rate", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
        }}
        onChange={(next) =>
          new Promise<boolean>((resolve) => {
            pending.push({ next, resolve });
          })
        }
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    await act(async () => pending[0].resolve(true));
    expect(input).toHaveValue("7.5");

    await user.clear(input);
    await user.type(input, "7.8{Enter}");
    await act(async () => pending[1].resolve(false));

    expect(input).toHaveValue("7.5");
  });

  it("reuses the pending rate save when an equivalent draft is blurred", async () => {
    const user = userEvent.setup();
    let finishSave!: (saved: boolean) => void;
    const onChange = vi.fn(
      () =>
        new Promise<boolean>((resolve) => {
          finishSave = resolve;
        }),
    );
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
        }}
        onChange={onChange}
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    expect(onChange).toHaveBeenCalledTimes(1);

    await user.type(input, "0");
    expect(input).toHaveValue("7.50");
    await user.tab();
    expect(onChange).toHaveBeenCalledTimes(1);

    await act(async () => finishSave(false));
    expect(input).toHaveValue("7");
  });

  it("persists a revert to the saved rate while another rate save is pending", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    render(
      <UsageDisplaySection
        value={{
          currency: "CNY",
          rateSource: "manual",
          exchangeRates: { CNY: 7 },
        }}
        onChange={(next) =>
          new Promise<boolean>((resolve) => {
            pending.push({ next, resolve });
          })
        }
      />,
    );

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    expect(pending).toHaveLength(1);

    await user.clear(input);
    await user.type(input, "7");
    await user.tab();
    expect(pending).toHaveLength(1);

    await act(async () => pending[0].resolve(true));
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].next.exchangeRates?.CNY).toBe(7);
    await act(async () => pending[1].resolve(true));
    expect(input).toHaveValue("7");
  });

  it("preserves a newer manual rate draft when an earlier save succeeds", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        exchangeRates: { CNY: 7 },
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (saved) => {
                  if (saved) setValue(next);
                  resolve(saved);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    expect(pending).toHaveLength(1);

    await user.clear(input);
    await user.type(input, "7.8");
    expect(input).toHaveValue("7.8");

    await act(async () => pending[0].resolve(true));
    expect(input).toHaveValue("7.8");

    await user.tab();
    expect(pending).toHaveLength(2);
    expect(pending[1].next.exchangeRates?.CNY).toBe(7.8);
    await act(async () => pending[1].resolve(true));
    expect(input).toHaveValue("7.8");
  });

  it("does not overwrite a newer manual rate draft when an earlier rate save fails", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (ok: boolean) => void;
    }> = [];

    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        exchangeRates: { CNY: 7 },
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (ok) => {
                  if (ok) setValue(next);
                  resolve(ok);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    expect(pending).toHaveLength(1);

    // 第一次保存还在途时继续修改草稿
    await user.clear(input);
    await user.type(input, "7.8");

    // 较早的 7.5 保存失败，不能覆盖用户正在编辑的 7.8
    await act(async () => {
      pending[0].resolve(false);
    });
    expect(input).toHaveValue("7.8");
  });

  it("does not overwrite the new currency rate when a previous currency rate save fails", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (ok: boolean) => void;
    }> = [];

    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        exchangeRates: { CNY: 7, EUR: 0.9 },
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (ok) => {
                  if (ok) setValue(next);
                  resolve(ok);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    expect(pending).toHaveLength(1);

    // CNY 汇率保存还在途时切到 EUR
    await pickCurrency(user, "EUR");
    expect(input).toHaveValue("0.9");
    expect(pending).toHaveLength(1);

    await act(async () => {
      pending[0].resolve(false);
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].next.currency).toBe("EUR");
    await act(async () => pending[1].resolve(true));
    expect(input).toHaveValue("0.9");
  });

  it("preserves a saved rate for another currency during queued edits", async () => {
    const user = userEvent.setup();
    const pending: Array<{
      next: UsageDisplaySettings;
      resolve: (saved: boolean) => void;
    }> = [];
    const Harness = () => {
      const [value, setValue] = useState<UsageDisplaySettings>({
        currency: "CNY",
        rateSource: "manual",
        exchangeRates: { CNY: 7, EUR: 0.9 },
      });
      return (
        <UsageDisplaySection
          value={value}
          onChange={(next) =>
            new Promise<boolean>((resolve) => {
              pending.push({
                next,
                resolve: (saved) => {
                  if (saved) setValue(next);
                  resolve(saved);
                },
              });
            })
          }
        />
      );
    };
    render(<Harness />);

    const input = screen.getByRole("textbox");
    await user.clear(input);
    await user.type(input, "7.5{Enter}");
    await pickCurrency(user, "EUR");
    await user.clear(input);
    await user.type(input, "0.95{Enter}");
    expect(pending).toHaveLength(1);

    await act(async () => pending[0].resolve(true));
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].next.currency).toBe("EUR");
    await act(async () => pending[1].resolve(true));
    await waitFor(() => expect(pending).toHaveLength(3));
    expect(pending[2].next.exchangeRates).toEqual({ CNY: 7.5, EUR: 0.95 });
    await act(async () => pending[2].resolve(true));
    expect(input).toHaveValue("0.95");
  });
});
