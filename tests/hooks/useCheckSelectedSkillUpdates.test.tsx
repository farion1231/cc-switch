import type { PropsWithChildren } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, it, vi } from "vitest";
import { useCheckSelectedSkillUpdates } from "@/hooks/useSkills";
import type { SkillUpdateCheckResult } from "@/lib/api/skills";

const checkUpdatesMock = vi.hoisted(() => vi.fn());

vi.mock("@/lib/api/skills", () => ({
  skillsApi: { checkUpdates: checkUpdatesMock },
}));

const updatesKey = ["skills", "updates"];
const alpha = { id: "alpha", name: "Alpha", remoteHash: "a" };
const beta = { id: "beta", name: "Beta", remoteHash: "b" };

const checkSelected = async (queryClient: QueryClient, ids: string[]) => {
  const { result } = renderHook(() => useCheckSelectedSkillUpdates(), {
    wrapper: ({ children }: PropsWithChildren) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    ),
  });
  await act(async () => {
    await result.current.mutateAsync(ids);
  });
};

it("adds the found updates to the last full check and keeps its time", async () => {
  const queryClient = new QueryClient();
  queryClient.setQueryData<SkillUpdateCheckResult>(
    updatesKey,
    { updates: [alpha], failures: [] },
    { updatedAt: 1000 },
  );
  checkUpdatesMock.mockResolvedValueOnce({ updates: [beta], failures: [] });

  await checkSelected(queryClient, ["beta"]);

  expect(checkUpdatesMock).toHaveBeenCalledWith(["beta"]);
  expect(queryClient.getQueryState(updatesKey)).toMatchObject({
    data: { updates: [alpha, beta], failures: [] },
    dataUpdatedAt: 1000,
  });
});

it("replaces the unreadable state of the checked repositories only", async () => {
  const queryClient = new QueryClient();
  const failureOf = (name: string) => ({
    owner: "owner",
    name,
    branch: "main",
    error: "offline",
  });
  queryClient.setQueryData(
    ["skills", "installed"],
    [
      { id: "beta", repoOwner: "owner", repoName: "readable-again" },
      { id: "gamma", repoOwner: "owner", repoName: "newly-unreadable" },
    ],
  );
  queryClient.setQueryData<SkillUpdateCheckResult>(updatesKey, {
    updates: [],
    failures: [failureOf("readable-again"), failureOf("unchecked")],
  });
  checkUpdatesMock.mockResolvedValueOnce({
    updates: [beta],
    failures: [failureOf("newly-unreadable")],
  });

  await checkSelected(queryClient, ["beta", "gamma"]);

  expect(
    queryClient.getQueryData<SkillUpdateCheckResult>(updatesKey)?.failures,
  ).toEqual([failureOf("unchecked"), failureOf("newly-unreadable")]);
});

it("does not present a selected check as a full check", async () => {
  const queryClient = new QueryClient();
  checkUpdatesMock.mockResolvedValueOnce({ updates: [beta], failures: [] });

  await checkSelected(queryClient, ["beta"]);

  expect(queryClient.getQueryState(updatesKey)).toMatchObject({
    data: { updates: [beta], failures: [] },
    dataUpdatedAt: 0,
  });
});
