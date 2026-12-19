import { render, screen } from "@testing-library/react";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import UsageFooter from "@/components/UsageFooter";
import type { UsageData } from "@/types";
import { usageKeys } from "@/lib/query/usage";
import { createTestQueryClient } from "../utils/testQueryClient";

const testI18n = createInstance();

beforeAll(async () => {
  await testI18n.use(initReactI18next).init({
    lng: "en",
    fallbackLng: "en",
    resources: {
      en: { translation: en },
    },
    interpolation: { escapeValue: false },
  });
});

function renderFooter(quotaDisplay: "left" | "used", data: UsageData[]) {
  const providerId = `openrouter-${quotaDisplay}`;
  const queryClient = createTestQueryClient();
  queryClient.setQueryDefaults(["settings"], { staleTime: Infinity });
  queryClient.setQueryData(["settings"], { quotaDisplay });
  queryClient.setQueryData(usageKeys.script(providerId, "codex"), {
    success: true,
    data,
  });

  return render(
    <I18nextProvider i18n={testI18n}>
      <QueryClientProvider client={queryClient}>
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
        />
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

describe("UsageFooter OpenRouter key limit", () => {
  it("shows Remaining limit when quota display is left", () => {
    renderFooter("left", [keyLimit()]);

    expect(screen.getByText("Remaining limit 42.50 USD")).toBeInTheDocument();
    expect(screen.queryByText(/Balance/)).not.toBeInTheDocument();
    expect(
      screen.getByTitle(/Total: 50\.00 USD.*Used: 7\.50 USD/),
    ).toBeInTheDocument();
  });

  it("shows Used when quota display is used", () => {
    renderFooter("used", [keyLimit()]);

    expect(screen.getByText("Used 7.50 USD")).toBeInTheDocument();
    expect(
      screen.queryByText("Remaining limit 42.50 USD"),
    ).not.toBeInTheDocument();
    expect(
      screen.getByTitle(/Total: 50\.00 USD.*Remaining limit 42\.50 USD/),
    ).toBeInTheDocument();
  });

  it("keeps account credits labeled Balance regardless of quota display", () => {
    renderFooter("used", [keyLimit({ remainingKind: undefined })]);

    expect(screen.getByText("Balance 42.50 USD")).toBeInTheDocument();
    expect(screen.queryByText("Used 7.50 USD")).not.toBeInTheDocument();
  });
});
