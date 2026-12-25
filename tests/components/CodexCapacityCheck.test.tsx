import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { CodexCapacityCheck } from "@/components/providers/forms/CodexCapacityCheck";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

it("checks only the selected account and clears stale results on model change", async () => {
  vi.mocked(invoke).mockResolvedValueOnce("capacity");
  render(
    <>
      <CodexCapacityCheck accountId="a" login="first" />
      <CodexCapacityCheck accountId="b" login="second" />
    </>,
  );
  fireEvent.click(screen.getByRole("button", { name: /second/ }));
  const input = screen.getByLabelText("usage.modelId");
  expect(input).toHaveAttribute("placeholder", "usage.modelId");
  fireEvent.change(input, { target: { value: " test-model " } });
  expect(invoke).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "codexProbe.run" }));
  expect(await screen.findByText("codexProbe.capacity")).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("check_codex_capacity", {
    accountId: "b",
    model: "test-model",
  });
  fireEvent.change(input, { target: { value: "other" } });
  expect(screen.queryByText("codexProbe.capacity")).toBeNull();
  vi.mocked(invoke).mockResolvedValueOnce("rejected");
  fireEvent.click(screen.getByRole("button", { name: "codexProbe.run" }));
  expect(await screen.findByText("codexProbe.rejected")).toBeInTheDocument();
});
