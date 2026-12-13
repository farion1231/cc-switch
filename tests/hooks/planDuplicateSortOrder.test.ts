import { describe, expect, it } from "vitest";
import { planDuplicateSortOrder } from "@/hooks/useDragSort";
import type { Provider } from "@/types";

const provider = (id: string, extra: Partial<Provider> = {}): Provider => ({
  id,
  name: id,
  settingsConfig: {},
  ...extra,
});

describe("planDuplicateSortOrder", () => {
  it("places the copy right after a never-sorted original (#4234)", () => {
    const providers = {
      a: provider("a", { createdAt: 1 }),
      b: provider("b", { createdAt: 2 }),
      c: provider("c", { createdAt: 3 }),
    };
    const plan = planDuplicateSortOrder(providers.a, providers, "en");
    expect(plan.newSortIndex).toBe(1);
    expect(plan.updates).toEqual([
      { id: "a", sortIndex: 0 },
      { id: "b", sortIndex: 2 },
      { id: "c", sortIndex: 3 },
    ]);
  });

  it("keeps sorted cards first when the original has no sortIndex", () => {
    const providers = {
      x: provider("x", { sortIndex: 0 }),
      a: provider("a", { createdAt: 1 }),
      b: provider("b", { createdAt: 2 }),
    };
    const plan = planDuplicateSortOrder(providers.a, providers, "en");
    expect(plan.newSortIndex).toBe(2);
    expect(plan.updates).toEqual([
      { id: "x", sortIndex: 0 },
      { id: "a", sortIndex: 1 },
      { id: "b", sortIndex: 3 },
    ]);
  });

  it("shifts only later cards when the original already has a sortIndex", () => {
    const providers = {
      a: provider("a", { sortIndex: 0 }),
      b: provider("b", { sortIndex: 1 }),
      c: provider("c", { sortIndex: 2 }),
    };
    const plan = planDuplicateSortOrder(providers.b, providers, "en");
    expect(plan.newSortIndex).toBe(2);
    expect(plan.updates).toEqual([{ id: "c", sortIndex: 3 }]);
  });
});
