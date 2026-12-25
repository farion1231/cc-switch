import { beforeEach, describe, expect, it, vi } from "vitest";
import { showScopedSuccess } from "@/lib/toast";

const sonnerMocks = vi.hoisted(() => {
  let nextId = 1;
  return {
    reset: () => {
      nextId = 1;
    },
    success: vi.fn(
      (_message: unknown, options?: { id?: string | number }) =>
        options?.id ?? `toast-${nextId++}`,
    ),
  };
});

vi.mock("sonner", () => ({
  toast: Object.assign(vi.fn(), {
    success: sonnerMocks.success,
    error: vi.fn(),
    info: vi.fn(),
    warning: vi.fn(),
  }),
}));

describe("showScopedSuccess", () => {
  beforeEach(() => {
    sonnerMocks.reset();
    sonnerMocks.success.mockClear();
  });

  it("isolates deduplication across different scopes and reuses within the same scope", () => {
    const codexId = showScopedSuccess("codex", "notifications.updateSuccess", {
      closeButton: true,
    });
    const agyId = showScopedSuccess("agy", "notifications.updateSuccess", {
      closeButton: true,
    });

    expect(codexId).toBe("toast-1");
    expect(agyId).toBe("toast-2");
    expect(sonnerMocks.success).toHaveBeenNthCalledWith(
      2,
      "notifications.updateSuccess",
      { closeButton: true },
    );

    const codexSecondId = showScopedSuccess(
      "codex",
      "notifications.updateSuccess",
      { closeButton: true },
    );
    expect(codexSecondId).toBe("toast-1");
    expect(sonnerMocks.success).toHaveBeenNthCalledWith(
      3,
      "notifications.updateSuccess",
      { closeButton: true, id: "toast-1" },
    );
  });
});
