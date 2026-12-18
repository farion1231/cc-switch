import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { PromptCopyDialog } from "@/components/prompts/PromptCopyDialog";
import { SessionDeleteDialog } from "@/components/sessions/SessionDialogs";
import { APP_IDS_WITH } from "@/config/appSpecs";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  promptsApi: { getPrompts: vi.fn(async () => ({})) },
}));

// 弹窗高度封顶 90vh：应用列表自己滚，标题和按钮不能跟着被压缩或挤出去（#10652）
function expectScrollsAboveFixedButtons(
  dialog: HTMLElement,
  scroller: HTMLElement,
) {
  // 只有直接放在弹窗下面的那一层才会被压矮
  expect(scroller.parentElement).toBe(dialog);
  expect(scroller).toHaveClass("min-h-0", "flex-auto", "overflow-y-auto");
  for (const button of within(dialog).getAllByRole("button")) {
    expect(scroller).not.toContainElement(button);
    expect(button.parentElement).toHaveClass("shrink-0");
  }
}

describe("dialogs that list every app", () => {
  it("scrolls the app list when copying a prompt", () => {
    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <PromptCopyDialog
          prompt={{ id: "p", name: "Prompt", content: "", enabled: false }}
          targets={APP_IDS_WITH.prompts}
          onCancel={vi.fn()}
          onConfirm={vi.fn()}
        />
      </QueryClientProvider>,
    );

    const dialog = screen.getByRole("dialog");
    const group = within(dialog).getByRole("group", {
      name: "prompts.copyDialog.legend",
    });
    expect(group).toContainElement(within(dialog).getByRole("list"));
    // Chromium 里 fieldset 被压矮后内容不会跟着缩
    expect(group.tagName).not.toBe("FIELDSET");
    expectScrollsAboveFixedButtons(dialog, group);
  });

  it("scrolls the app list when deleting sessions from many apps", () => {
    render(
      <SessionDeleteDialog
        targets={["claude", "codex", "gemini"].map((providerId) => ({
          providerId,
          sessionId: providerId,
        }))}
        pending={false}
        onConfirm={vi.fn()}
        onCancel={vi.fn()}
      />,
    );

    const dialog = screen.getByRole("alertdialog");
    expectScrollsAboveFixedButtons(dialog, within(dialog).getByRole("list"));
  });
});
