import { render, screen } from "@testing-library/react";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import de from "@/i18n/locales/de.json";
import ru from "@/i18n/locales/ru.json";
import zh from "@/i18n/locales/zh.json";
import zhTW from "@/i18n/locales/zh-TW.json";
import ja from "@/i18n/locales/ja.json";
import ko from "@/i18n/locales/ko.json";
import tr from "@/i18n/locales/tr.json";
import UsageFooter from "@/components/UsageFooter";
import type { UsageData } from "@/types";
import { providerUsageKeys } from "@/lib/query/usage";
import { createTestQueryClient } from "../utils/testQueryClient";

type SupportedLang = "en" | "de" | "ru" | "zh" | "zh-TW" | "ja" | "ko" | "tr";

const LANGS: SupportedLang[] = [
  "en",
  "de",
  "ru",
  "zh",
  "zh-TW",
  "ja",
  "ko",
  "tr",
];

const EXPECTED_LEFT: Record<SupportedLang, string> = {
  en: "Key left 42.50 USD",
  de: "Restlimit 42.50 USD",
  ru: "Осталось 42.50 USD",
  zh: "Key 剩余 42.50 USD",
  "zh-TW": "Key 剩餘 42.50 USD",
  ja: "残り上限 42.50 USD",
  ko: "남은 한도 42.50 USD",
  tr: "Kalan limit 42.50 USD",
};

const EXPECTED_USED: Record<SupportedLang, string> = {
  en: "Used 7.50 USD",
  de: "Verbraucht 7.50 USD",
  ru: "Потрачено 7.50 USD",
  zh: "已用 7.50 USD",
  "zh-TW": "已用 7.50 USD",
  ja: "使用済み 7.50 USD",
  ko: "사용됨 7.50 USD",
  tr: "Kullanılan 7.50 USD",
};

const EXPECTED_FULL_REMAINING: Record<SupportedLang, string> = {
  en: "Remaining limit 42.50 USD",
  de: "Verbleibendes Limit 42.50 USD",
  ru: "Остаток лимита 42.50 USD",
  zh: "剩余额度 42.50 USD",
  "zh-TW": "剩餘額度 42.50 USD",
  ja: "残り上限 42.50 USD",
  ko: "남은 한도 42.50 USD",
  tr: "Kalan limit 42.50 USD",
};

const EXPECTED_BALANCE: Record<SupportedLang, string> = {
  en: "Balance 42.50 USD",
  de: "Guthaben 42.50 USD",
  ru: "Баланс 42.50 USD",
  zh: "余额 42.50 USD",
  "zh-TW": "餘額 42.50 USD",
  ja: "残高 42.50 USD",
  ko: "잔액 42.50 USD",
  tr: "Bakiye 42.50 USD",
};

const testI18n = createInstance();

beforeAll(async () => {
  await testI18n.use(initReactI18next).init({
    lng: "en",
    fallbackLng: "en",
    supportedLngs: LANGS,
    nonExplicitSupportedLngs: false,
    load: "currentOnly",
    resources: {
      en: { translation: en },
      de: { translation: de },
      ru: { translation: ru },
      zh: { translation: zh },
      "zh-TW": { translation: zhTW },
      ja: { translation: ja },
      ko: { translation: ko },
      tr: { translation: tr },
    },
    interpolation: { escapeValue: false },
  });
});

async function renderFooter(
  quotaDisplay: "left" | "used",
  data: UsageData[],
  {
    lang = "en",
    inline = true,
  }: {
    lang?: SupportedLang;
    inline?: boolean;
  } = {},
) {
  await testI18n.changeLanguage(lang);
  const providerId = "openrouter-visual";
  const queryClient = createTestQueryClient();
  queryClient.setQueryDefaults(["settings"], { staleTime: Infinity });
  queryClient.setQueryData(["settings"], { quotaDisplay });
  queryClient.setQueryData(providerUsageKeys.script(providerId, "codex"), {
    success: true,
    data,
  });

  return render(
    <I18nextProvider i18n={testI18n}>
      <QueryClientProvider client={queryClient}>
        <div data-testid="quota-column" style={{ width: inline ? 136 : 420 }}>
          <UsageFooter
            provider={{
              id: providerId,
              name: "OpenRouter",
              settingsConfig: {},
              meta: {},
            }}
            providerId={providerId}
            appId="codex"
            usageEnabled
            inline={inline}
          />
        </div>
      </QueryClientProvider>
    </I18nextProvider>,
  );
}

const keyLimit = (overrides: Partial<UsageData> = {}): UsageData => ({
  planName: "OpenRouter",
  total: 50,
  remaining: 42.5,
  used: 7.5,
  unit: "USD",
  isValid: true,
  remainingKind: "keyLimit",
  ...overrides,
});

function expectTooltip(fullRemaining: string) {
  const column = screen.getByTestId("quota-column");
  const title = Array.from(column.querySelectorAll("[title]"))
    .map((element) => element.getAttribute("title") ?? "")
    .find((value) => value.includes(fullRemaining));
  expect(title).toBeDefined();
  expect(title).toContain("50.00 USD");
  expect(title).toContain("7.50 USD");
  expect(title).toContain(fullRemaining);
}

function displayedText(inline = true): string {
  const column = screen.getByTestId("quota-column");
  if (inline) {
    const text = Array.from(column.querySelectorAll(".truncate")).find((el) =>
      /\d/.test(el.textContent ?? ""),
    );
    return text?.textContent?.trim() ?? "";
  }
  const value = column.querySelector(
    "span.whitespace-nowrap.tabular-nums.text-fg-1",
  );
  return value?.textContent?.trim() ?? "";
}

describe("UsageFooter OpenRouter key limit", () => {
  it("uses short Key left labels in inline compact layout for every locale", async () => {
    for (const lang of LANGS) {
      const { unmount } = await renderFooter("left", [keyLimit()], { lang });
      expect(displayedText()).toBe(EXPECTED_LEFT[lang]);
      expect(displayedText()).not.toBe(EXPECTED_BALANCE[lang]);
      expectTooltip(EXPECTED_FULL_REMAINING[lang]);
      unmount();
    }
  });

  it("uses short Used labels in inline compact layout for every locale", async () => {
    for (const lang of LANGS) {
      const { unmount } = await renderFooter("used", [keyLimit()], { lang });
      expect(displayedText()).toBe(EXPECTED_USED[lang]);
      expect(displayedText()).not.toBe(EXPECTED_BALANCE[lang]);
      expectTooltip(EXPECTED_FULL_REMAINING[lang]);
      unmount();
    }
  });

  it("includes Total, Used and full Remaining limit in the inline Left tooltip", async () => {
    await renderFooter("left", [keyLimit()], { lang: "en" });

    expect(displayedText()).toBe("Key left 42.50 USD");
    expect(displayedText()).not.toContain("Balance");
    expect(
      screen.getByTitle(
        /Total: 50\.00 USD.*Used: 7\.50 USD.*Remaining limit 42\.50 USD/,
      ),
    ).toBeInTheDocument();
  });

  it("keeps account credits labeled Balance in inline layout regardless of quota display", async () => {
    for (const lang of LANGS) {
      for (const display of ["left", "used"] as const) {
        const { unmount } = await renderFooter(
          display,
          [keyLimit({ remainingKind: undefined })],
          { lang },
        );
        expect(displayedText()).toBe(EXPECTED_BALANCE[lang]);
        expect(displayedText()).not.toBe(EXPECTED_LEFT[lang]);
        expect(displayedText()).not.toBe(EXPECTED_USED[lang]);
        unmount();
      }
    }
  });

  it("compacts large key-limit amounts in the main row while keeping full tooltip values", async () => {
    const large = keyLimit({ remaining: 2000, total: 5000, used: 3000 });
    const left = await renderFooter("left", [large], { lang: "en" });
    expect(displayedText()).toBe("Key left 2K USD");
    expect(
      screen.getByTitle(
        /Total: 5000\.00 USD.*Used: 3000\.00 USD.*Remaining limit 2000\.00 USD/,
      ),
    ).toBeInTheDocument();
    left.unmount();

    const used = await renderFooter("used", [large], { lang: "en" });
    expect(displayedText()).toBe("Used 3K USD");
    expect(
      screen.getByTitle(
        /Total: 5000\.00 USD.*Used: 3000\.00 USD.*Remaining limit 2000\.00 USD/,
      ),
    ).toBeInTheDocument();
    used.unmount();

    const huge = keyLimit({
      remaining: 999_999_999_999.99,
      total: 1_999_999_999_999.98,
      used: 999_999_999_999.99,
    });
    const extreme = await renderFooter("left", [huge], { lang: "en" });
    expect(displayedText()).toBe("Key left 1T USD");
    expect(
      screen.getByTitle(
        /Total: 1999999999999\.98 USD.*Used: 999999999999\.99 USD.*Remaining limit 999999999999\.99 USD/,
      ),
    ).toBeInTheDocument();
    extreme.unmount();
  });

  it("keeps full tooltip details in the normal non-inline card layout", async () => {
    await renderFooter("left", [keyLimit()], { lang: "en", inline: false });

    expect(displayedText(false)).toBe("Key left 42.50 USD");
    expect(
      screen.getByTitle(
        /Total: 50\.00 USD.*Used: 7\.50 USD.*Remaining limit 42\.50 USD/,
      ),
    ).toBeInTheDocument();
  });
});
