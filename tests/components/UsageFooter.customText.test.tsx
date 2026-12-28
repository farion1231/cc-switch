import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import UsageFooter from "@/components/UsageFooter";
import { usageKeys } from "@/lib/query/usage";
import type { UsageData } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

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
    </QueryClientProvider>,
  );
}

describe("custom usage card text", () => {
  const extra = JSON.stringify({
    cardText: "3.21M today",
    note: "Daily usage",
  });

  it("uses the extractor text inline and keeps the original amount in the tooltip", () => {
    renderUsage([{ used: 3208800, unit: "tokens", extra }], true);
    expect(screen.getByText("3.21M today")).toBeVisible();
    const title = screen.getByRole("button").getAttribute("title");
    expect(title).toContain("Daily usage");
    expect(title).toContain("3208800.00 tokens");
    expect(title).not.toContain("cardText");
  });

  it("preserves the numeric meter and each plan's own note", () => {
    renderUsage([
      { planName: "First", remaining: 25, total: 100, extra },
      { planName: "Second", remaining: 0, total: 40, extra: "Plain note" },
    ]);
    const [first, second] = screen.getAllByRole("meter");
    expect(first).toHaveAccessibleName("First: 3.21M today");
    expect(first).toHaveAttribute("aria-valuenow", "25");
    expect(second).toHaveAttribute("aria-valuenow", "0");
    expect(screen.getByText("Daily usage")).toBeVisible();
    expect(screen.getByText("Plain note")).toBeVisible();
    expect(screen.queryByText(extra)).toBeNull();
  });

  it("keeps invalid results and built-in templates on their normal display", () => {
    renderUsage([{ isValid: false, used: 30, extra }]);
    renderUsage([{ used: 30, extra }], true, "general");
    expect(screen.queryByText("3.21M today")).toBeNull();
    expect(screen.getByText(/30\.00/)).toBeVisible();
  });

  it.each(["{bad", '{"cardText":42}', '{"cardText":" "}'])(
    "leaves %s as a plain note",
    (raw) => {
      renderUsage([{ used: 12, extra: raw }]);
      expect(screen.getByText(raw)).toBeVisible();
      expect(screen.getByText(/12\.00/)).toBeVisible();
    },
  );
});
