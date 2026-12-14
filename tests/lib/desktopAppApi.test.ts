import { describe, expect, it } from "vitest";
import { http, HttpResponse } from "msw";
import { DESKTOP_CAPABLE_APPS, desktopAppApi } from "@/lib/api/desktopApp";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";

describe("desktopAppApi", () => {
  it("declares all 7 compatible desktop applications", () => {
    expect([...DESKTOP_CAPABLE_APPS].sort()).toEqual([
      "agy",
      "claude-desktop",
      "codex",
      "dsh",
      "opencode",
      "workbuddy",
      "zcode",
    ]);
  });

  it("invokes desktop app status and restart commands", async () => {
    const calls: Array<{ url: string; body: unknown }> = [];
    server.use(
      http.post(
        `${TAURI_ENDPOINT}/get_desktop_app_status`,
        async ({ request }) => {
          calls.push({
            url: "get_desktop_app_status",
            body: await request.json(),
          });
          return HttpResponse.json({
            supported: true,
            installed: true,
            running: false,
            displayName: "Codex",
          });
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/restart_desktop_app`,
        async ({ request }) => {
          calls.push({
            url: "restart_desktop_app",
            body: await request.json(),
          });
          return HttpResponse.json(null);
        },
      ),
    );

    const status = await desktopAppApi.getStatus("codex", true);
    expect(status).toEqual({
      supported: true,
      installed: true,
      running: false,
      displayName: "Codex",
    });

    await desktopAppApi.restart("dsh");

    expect(calls).toEqual([
      {
        url: "get_desktop_app_status",
        body: { app: "codex", forceRefresh: true },
      },
      { url: "restart_desktop_app", body: { app: "dsh" } },
    ]);
  });
});
