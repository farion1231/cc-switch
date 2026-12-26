import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import UnifiedSkillsPanel from "@/components/skills/UnifiedSkillsPanel";
import { skillsApi, type InstalledSkill } from "@/lib/api/skills";
import { createTestQueryClient } from "../utils/testQueryClient";

vi.mock("@/components/mcp/useVisibleAppIds", () => ({
  useVisibleAppIds: () => ["claude", "codex"],
}));

afterEach(() => {
  vi.restoreAllMocks();
});

async function partialUpdate(
  failedApps: ("claude" | "codex")[],
  refreshedHash = "v2",
) {
  const client = createTestQueryClient();
  const skill: InstalledSkill = {
    id: "owner/repo:alpha",
    directory: "alpha",
    name: "Alpha",
    apps: {
      claude: true,
      codex: true,
      gemini: false,
      opencode: false,
      openclaw: false,
      hermes: false,
      pi: false,
    },
    installedAt: 1,
    updatedAt: 1,
    contentHash: "v1",
  };
  const update = { id: skill.id, name: skill.name, remoteHash: "v2" };
  const other = { id: "other", name: "Other", remoteHash: "v2" };
  client.setQueryData(["skills", "installed"], [skill]);
  client.setQueryData(["skills", "updates"], {
    updates: [update, other],
    failures: [],
  });
  vi.spyOn(skillsApi, "refreshLocalMetadata").mockResolvedValue(0);
  vi.spyOn(skillsApi, "scanUnmanaged").mockResolvedValue([]);
  const refresh = vi
    .spyOn(skillsApi, "getInstalled")
    .mockResolvedValue([{ ...skill, contentHash: refreshedHash }]);
  const download = vi.spyOn(skillsApi, "updateSkill").mockResolvedValue({
    ...skill,
    contentHash: "v2",
    failedApps,
  });
  const toggle = vi.spyOn(skillsApi, "toggleApp").mockResolvedValue(true);
  render(
    <QueryClientProvider client={client}>
      <UnifiedSkillsPanel />
    </QueryClientProvider>,
  );
  await userEvent.click(
    screen.getByRole("button", { name: "skillsPage.rowUpdateAria" }),
  );
  await waitFor(() => expect(failedCells()).toHaveLength(failedApps.length));
  return { client, skill, update, other, download, toggle, refresh };
}

const failedCells = () =>
  screen.queryAllByRole("button", { name: "appMatrix.cell.fail" });
const updateButton = () =>
  screen.queryByRole("button", { name: "skillsPage.rowUpdateAria" });

it("clears only the recovered Skill after a direct cell retry without another download", async () => {
  const { client, skill, toggle, download, other } = await partialUpdate([
    "codex",
  ]);
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(failedCells()).toHaveLength(0));
  expect(toggle).toHaveBeenCalledWith(skill.id, "codex", true);
  expect(download).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(updateButton()).not.toBeInTheDocument());
  expect(
    screen.queryByRole("button", { name: "skillsPage.updateAllCount" }),
  ).not.toBeInTheDocument();
  expect(client.getQueryData(["skills", "updates"])).toEqual({
    updates: [other],
    failures: [],
  });
});

it("keeps the update until the last failed app recovers", async () => {
  await partialUpdate(["claude", "codex"]);
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(failedCells()).toHaveLength(1));
  expect(updateButton()).toBeInTheDocument();
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(updateButton()).not.toBeInTheDocument());
});

it("keeps the update when the refreshed source no longer matches the target", async () => {
  await partialUpdate(["codex"], "local-edit");
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(failedCells()).toHaveLength(0));
  expect(updateButton()).toBeInTheDocument();
});

it("keeps a failed retry available and clears the update on a later success", async () => {
  const { client, toggle } = await partialUpdate(["codex"]);
  toggle.mockRejectedValueOnce(new Error("Still blocked"));
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(toggle).toHaveBeenCalledTimes(1));
  await waitFor(() => expect(client.isMutating()).toBe(0));
  expect(failedCells()).toHaveLength(1);
  expect(updateButton()).toBeInTheDocument();
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(updateButton()).not.toBeInTheDocument());
});

it("does not clear an update from optimistic data when the installed list fails to refresh", async () => {
  const { client, refresh, update, other } = await partialUpdate(["codex"]);
  refresh.mockRejectedValueOnce(new Error("Refresh failed"));
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(refresh).toHaveBeenCalled());
  await waitFor(() => expect(client.isMutating()).toBe(0));
  expect(client.getQueryData(["skills", "updates"])).toEqual({
    updates: [update, other],
    failures: [],
  });
});

it("does not remove a newer update received during the retry", async () => {
  const { client, toggle, update } = await partialUpdate(["codex"]);
  const newer = { updates: [{ ...update, remoteHash: "v3" }], failures: [] };
  toggle.mockImplementationOnce(async () => {
    client.setQueryData(["skills", "updates"], newer);
    return true;
  });
  await userEvent.click(failedCells()[0]);
  await waitFor(() => expect(failedCells()).toHaveLength(0));
  expect(client.getQueryData(["skills", "updates"])).toEqual(newer);
  expect(updateButton()).toBeInTheDocument();
});
