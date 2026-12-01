import type { ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { http, HttpResponse } from "msw";
import { describe, expect, it } from "vitest";
import { useVisibleAppIds } from "@/components/mcp/useVisibleAppIds";
import { APP_IDS_WITH } from "@/config/appSpecs";
import { server } from "../msw/server";
import { createTestQueryClient } from "../utils/testQueryClient";

function renderVisibleApps(appIds = APP_IDS_WITH.mcp) {
  const client = createTestQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return renderHook(() => useVisibleAppIds(appIds), { wrapper });
}

describe("useVisibleAppIds", () => {
  it("returns [] while get_settings is pending so disabled apps never flash", async () => {
    let resolveSettings!: (value: Record<string, unknown>) => void;
    const pendingSettings = new Promise<Record<string, unknown>>((resolve) => {
      resolveSettings = resolve;
    });
    server.use(
      http.post("http://tauri.local/get_settings", async () =>
        HttpResponse.json(await pendingSettings),
      ),
    );

    const { result } = renderVisibleApps(["claude", "codex", "gemini"]);
    expect(result.current).toEqual([]);

    resolveSettings({
      visibleApps: { claude: true, codex: false, gemini: true },
    });
    await waitFor(() => expect(result.current).toEqual(["claude", "gemini"]));
  });

  it("filters out apps disabled in settings.visibleApps", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({
          visibleApps: {
            claude: true,
            codex: false,
            gemini: false,
            hermes: true,
          },
        }),
      ),
    );

    const { result } = renderVisibleApps([
      "claude",
      "codex",
      "gemini",
      "hermes",
    ]);
    await waitFor(() => expect(result.current).toEqual(["claude", "hermes"]));
  });

  it("orders visible apps according to settings.appOrder", async () => {
    server.use(
      http.post("http://tauri.local/get_settings", () =>
        HttpResponse.json({
          visibleApps: { claude: true, codex: true, gemini: true },
          appOrder: ["gemini", "claude", "codex"],
        }),
      ),
    );

    const { result } = renderVisibleApps(["claude", "codex", "gemini"]);
    await waitFor(() =>
      expect(result.current).toEqual(["gemini", "claude", "codex"]),
    );
  });
});
