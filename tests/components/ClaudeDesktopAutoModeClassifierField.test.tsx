import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import type { Settings } from "@/types";
import { ClaudeDesktopAutoModeClassifierField } from "@/components/providers/mode/ClaudeDesktopAutoModeClassifierField";
import { server } from "../msw/server";
import { setSettings } from "../msw/state";
import { createTestQueryClient } from "../utils/testQueryClient";

const toastMock = vi.hoisted(() => ({
  error: vi.fn(),
}));
vi.mock("@/lib/toast", () => ({
  toast: toastMock,
}));

const TAURI_ENDPOINT = "http://tauri.local";
const LABEL = "Auto Mode 审查模型";
const DEFAULT_OPTION = "不设置（沿用 Desktop 默认）";

let saved: Settings[] = [];

function renderField(settings: Partial<Settings> = {}) {
  setSettings(settings);
  saved = [];
  server.use(
    http.post(`${TAURI_ENDPOINT}/save_settings`, async ({ request }) => {
      const { settings: next } = (await request.json()) as {
        settings: Settings;
      };
      saved.push(next);
      // 真实 save_settings 整份反序列化：前端不带的键（undefined）就是没设。
      setSettings({
        ...next,
        claudeDesktopAutoModeClassifier: next.claudeDesktopAutoModeClassifier,
      });
      return HttpResponse.json(true);
    }),
  );
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ClaudeDesktopAutoModeClassifierField />
    </QueryClientProvider>,
  );
}

describe("ClaudeDesktopAutoModeClassifierField", () => {
  beforeEach(() => {
    toastMock.error.mockClear();
    // Radix Select 打开时会滚动到选中项，jsdom 没有实现
    Element.prototype.scrollIntoView = vi.fn();
  });

  it("默认不设置，保存按档位解析的全局选择", async () => {
    const user = userEvent.setup();
    renderField();
    const select = await screen.findByRole("combobox", { name: LABEL });
    await waitFor(() => expect(select).toBeEnabled());
    expect(select).toHaveTextContent(DEFAULT_OPTION);

    await user.click(select);
    await user.click(await screen.findByRole("option", { name: "Haiku" }));

    await waitFor(() =>
      expect(saved.at(-1)?.claudeDesktopAutoModeClassifier).toBe("haiku"),
    );
    expect(select).toHaveTextContent("Haiku");
  });

  it("编辑时回显已选档位，选回不设置时不再提交该字段", async () => {
    const user = userEvent.setup();
    renderField({ claudeDesktopAutoModeClassifier: "opus" });
    const select = await screen.findByRole("combobox", { name: LABEL });
    await waitFor(() => expect(select).toBeEnabled());
    expect(select).toHaveTextContent("Opus");

    await user.click(select);
    await user.click(
      await screen.findByRole("option", { name: DEFAULT_OPTION }),
    );

    await waitFor(() => expect(saved.length).toBeGreaterThan(0));
    expect("claudeDesktopAutoModeClassifier" in saved.at(-1)!).toBe(false);
    expect(select).toHaveTextContent(DEFAULT_OPTION);
  });

  it("后端拒绝时提示错误并保持已保存的档位", async () => {
    const user = userEvent.setup();
    renderField({ claudeDesktopAutoModeClassifier: "sonnet" });
    server.use(
      http.post(`${TAURI_ENDPOINT}/save_settings`, () =>
        HttpResponse.json("rewrite failed", { status: 500 }),
      ),
    );
    const select = await screen.findByRole("combobox", { name: LABEL });
    await waitFor(() => expect(select).toBeEnabled());

    await user.click(select);
    await user.click(await screen.findByRole("option", { name: "Haiku" }));

    await waitFor(() => expect(toastMock.error).toHaveBeenCalled());
    expect(select).toHaveTextContent("Sonnet");
  });
});
