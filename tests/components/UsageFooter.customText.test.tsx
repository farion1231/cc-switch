import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { beforeAll, describe, expect, it } from "vitest";
import { createInstance } from "i18next";
import { I18nextProvider, initReactI18next } from "react-i18next";
import en from "@/i18n/locales/en.json";
import UsageFooter from "@/components/UsageFooter";
import { usageKeys } from "@/lib/query/usage";
import type { UsageData } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

const i18n = createInstance();

beforeAll(async () => {
  await i18n.use(initReactI18next).init({
    lng: "en",
    resources: { en: { translation: en } },
  });
});

function renderUsage(
  data: UsageData[],
  inline = false,
  templateType: "custom" | "general" = "custom",
) {
  const client = createTestQueryClient();
  client.setQueryData(usageKeys.script("test", "claude"), {
    success: true,
    data,
  });
  return render(
    <I18nextProvider i18n={i18n}>
      <QueryClientProvider client={client}>
        <UsageFooter
          provider={{
            id: "test",
            name: "Test",
            settingsConfig: {},
            meta: {
              usage_script: {
                enabled: true,
                code: "",
                language: "javascript",
                templateType,
              },
            },
          }}
          providerId="test"
          appId="claude"
          usageEnabled
          inline={inline}
        />
      </QueryClientProvider>
    </I18nextProvider>,
  );
}

describe("custom usage card text", () => {
  const cardText = "3.21M today";

  it("uses the extractor text inline and keeps the amount and plain note in the tooltip", () => {
    renderUsage(
      [
        {
          used: 3208800,
          unit: "tokens",
          cardText: " 3.21M today ",
          extra: "Daily usage",
        },
      ],
      true,
    );
    expect(screen.getByText(cardText)).toBeVisible();
    const title = screen.getByRole("button").getAttribute("title");
    expect(title).toContain("Daily usage");
    expect(title).toContain("3208800.00 tokens");
  });

  it("preserves the numeric meter and each plan's own note", () => {
    renderUsage([
      {
        planName: "First",
        remaining: 25,
        total: 100,
        cardText,
        extra: "Daily usage",
      },
      { planName: "Second", remaining: 0, total: 40, extra: "Plain note" },
    ]);
    const [first, second] = screen.getAllByRole("meter");
    expect(first).toHaveAccessibleName("First: 3.21M today");
    expect(first).toHaveAttribute("aria-valuenow", "25");
    expect(second).toHaveAttribute("aria-valuenow", "0");
    expect(screen.getByText("Daily usage")).toBeVisible();
    expect(screen.getByText("Plain note")).toBeVisible();
  });

  it("keeps only one copy of the remaining key limit in the tooltip", () => {
    renderUsage(
      [
        {
          remaining: 25,
          remainingKind: "keyLimit",
          total: 100,
          unit: "USD",
          cardText,
        },
      ],
      true,
    );
    expect(screen.getByText(cardText)).toBeVisible();
    const title = screen.getByRole("button").getAttribute("title");
    expect(title?.match(/25\.00 USD/g)).toHaveLength(1);
  });

  it("keeps the original balance in the tooltip", () => {
    renderUsage([{ remaining: 12, unit: "USD", cardText }], true);
    expect(screen.getByText(cardText)).toBeVisible();
    expect(screen.getByRole("button").getAttribute("title")).toContain(
      "12.00 USD",
    );
  });

  it("keeps invalid results and built-in templates on their normal display", () => {
    renderUsage([{ isValid: false, used: 30, cardText }]);
    renderUsage([{ used: 30, cardText }], true, "general");
    expect(screen.queryByText(cardText)).toBeNull();
    expect(screen.getByText(/30\.00/)).toBeVisible();
  });

  it("ignores blank card text and treats even JSON-looking notes as plain text", () => {
    const extra = '{"cardText":"Only a note"}';
    renderUsage([{ used: 12, cardText: "  ", extra }]);
    expect(screen.getByText(extra)).toBeVisible();
    expect(screen.getByText(/12\.00/)).toBeVisible();
  });
});
