import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { SafeguardsClassifierPanel } from "@/components/settings/SafeguardsClassifierPanel";
import { createTestQueryClient } from "../utils/testQueryClient";

const mocks = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  get: vi.fn(),
  save: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@/lib/query", () => ({
  useSettingsQuery: () => ({ data: mocks.settings }),
}));

vi.mock("@/lib/api", () => ({
  settingsApi: { get: mocks.get, save: mocks.save },
}));

vi.mock("@/lib/toast", () => ({ toast: { error: vi.fn() } }));

function renderPanel(settings: Record<string, unknown>) {
  mocks.settings = settings;
  mocks.get.mockResolvedValue(settings);
  mocks.save.mockResolvedValue(settings);
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <SafeguardsClassifierPanel />
    </QueryClientProvider>,
  );
}

describe("SafeguardsClassifierPanel", () => {
  beforeEach(() => {
    mocks.get.mockReset();
    mocks.save.mockReset();
  });

  it("only edits tuning and preserves legacy provider/model until migration", async () => {
    const settings = {
      safeguardsClassifier: {
        providerId: "provider-1",
        model: "legacy-model",
        timeoutSecs: 30,
      },
    };
    renderPanel(settings);

    const transcript = screen.getByLabelText(
      "settings.advanced.safeguards.transcriptChars",
    );
    await waitFor(() => expect(transcript).toBeInTheDocument());
    expect(
      document.querySelector("#safeguards-classifier-provider"),
    ).toBeNull();
    expect(document.querySelector("#safeguards-classifier-model")).toBeNull();

    fireEvent.change(transcript, { target: { value: "12000" } });
    fireEvent.blur(transcript);
    await waitFor(() => expect(mocks.save).toHaveBeenCalledOnce());
    expect(mocks.save.mock.calls[0][0].safeguardsClassifier).toEqual({
      providerId: "provider-1",
      model: "legacy-model",
      timeoutSecs: 30,
      transcriptChars: 12000,
    });
  });

  it("saves only tuning fields for per-provider setup", async () => {
    renderPanel({});
    const timeout = screen.getByLabelText(
      "settings.advanced.safeguards.timeoutSecs",
    );
    fireEvent.change(timeout, { target: { value: "40" } });
    fireEvent.blur(timeout);

    await waitFor(() => expect(mocks.save).toHaveBeenCalledOnce());
    expect(mocks.save.mock.calls[0][0].safeguardsClassifier).toEqual({
      timeoutSecs: 40,
    });
  });
});
