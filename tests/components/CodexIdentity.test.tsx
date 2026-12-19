import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { CodexIdentity } from "@/components/providers/mode/CodexIdentity";
import { createTestQueryClient } from "../utils/testQueryClient";
import type { Provider } from "@/types";

const invoke = vi.hoisted(() => vi.fn().mockResolvedValue(null));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/toast", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

it("uses official models by default and requires an independent provider when signed out", async () => {
  Element.prototype.scrollIntoView = vi.fn();
  const providers = [
    { id: "b", name: "B", category: "official" },
    { id: "relay", name: "Relay", meta: { apiFormat: "openai_responses" } },
    { id: "chat", name: "Chat", meta: { apiFormat: "openai_chat" } },
  ] as Provider[];
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <CodexIdentity current="b" providers={providers} />
    </QueryClientProvider>,
  );
  const open = () =>
    userEvent.click(
      screen.getByRole("button", { name: "codexIdentity.title" }),
    );
  await open();
  const apply = () =>
    screen.getByRole("button", { name: "codexIdentity.apply" });
  await waitFor(() => expect(apply()).toBeEnabled());
  await userEvent.click(apply());
  expect(invoke).toHaveBeenCalledWith("switch_codex_identity", {
    official: "b",
    model: null,
  });
  await open();
  const [account, model] = screen.getAllByRole("combobox");
  await userEvent.click(account);
  await userEvent.click(
    screen.getByRole("option", { name: "codexIdentity.off" }),
  );
  expect(apply()).toBeDisabled();
  await userEvent.click(model);
  expect(screen.queryByText("Chat")).toBeNull();
  await userEvent.click(screen.getByRole("option", { name: "Relay" }));
  await userEvent.click(apply());
  expect(invoke).toHaveBeenCalledWith("switch_codex_identity", {
    official: null,
    model: "relay",
  });
});
