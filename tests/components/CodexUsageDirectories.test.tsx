import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CodexUsageDirectories } from "@/components/settings/CodexUsageDirectories";
import { settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";

vi.mock("@/lib/api", () => ({
  settingsApi: { pickDirectory: vi.fn(), checkCodexUsageDir: vi.fn() },
}));
vi.mock("@/lib/toast", () => ({ toast: { info: vi.fn(), error: vi.fn() } }));

describe("Codex usage directories", () => {
  it("appends validated homes and removes only the selected path", async () => {
    const save = vi.fn().mockResolvedValue(true);
    const dirs = ["/profiles/personal", "/profiles/work"];
    const picked = "D:\\工作 项目\\Codex";
    vi.mocked(settingsApi.pickDirectory).mockResolvedValueOnce(picked);
    vi.mocked(settingsApi.checkCodexUsageDir).mockResolvedValueOnce("valid");
    render(
      <CodexUsageDirectories dirs={dirs} disabled={false} onChange={save} />,
    );
    fireEvent.click(screen.getByRole("button", { name: "common.add" }));
    await waitFor(() => expect(save).toHaveBeenCalledWith([...dirs, picked]));
    expect(settingsApi.checkCodexUsageDir).toHaveBeenCalledWith(picked);
    fireEvent.click(
      screen.getAllByRole("button", { name: /codexUsageRemove/ })[0],
    );
    expect(save).toHaveBeenLastCalledWith([dirs[1]]);
  });

  it.each(["invalid", "duplicate"] as const)(
    "rejects a %s home",
    async (status) => {
      const save = vi.fn();
      vi.mocked(settingsApi.pickDirectory).mockResolvedValueOnce("/alias");
      vi.mocked(settingsApi.checkCodexUsageDir).mockResolvedValueOnce(status);
      render(<CodexUsageDirectories disabled={false} onChange={save} />);
      fireEvent.click(screen.getByRole("button", { name: "common.add" }));
      await waitFor(() =>
        expect(
          status === "invalid" ? toast.error : toast.info,
        ).toHaveBeenCalled(),
      );
      expect(save).not.toHaveBeenCalled();
    },
  );
});
