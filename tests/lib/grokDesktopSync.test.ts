import { readFileSync } from "node:fs";
import type { TFunction } from "i18next";
import { describe, expect, it } from "vitest";
import { grokDesktopSyncMessage } from "@/lib/grokDesktopSync";

const t = ((key: string, options?: { error?: string }) =>
  options?.error ? `${key}|${options.error}` : key) as unknown as TFunction;

describe("grokDesktopSyncMessage", () => {
  it("has its own message for every code the backend sends", () => {
    const source = readFileSync(
      "src-tauri/src/services/grokbuild_desktop_account/mod.rs",
      "utf8",
    );
    const mapping = source.slice(
      source.indexOf("impl From<AppError> for DesktopSyncNotice"),
      source.indexOf("fn syncs_byok"),
    );
    const codes = Array.from(
      mapping.matchAll(/=> "([a-z_]+)"/g),
      (match) => match[1],
    ).filter((code) => code !== "failed");
    expect(codes).toHaveLength(4);
    expect(source).toContain(
      'const NOTICE_RESTART_REQUIRED: &str = "restart_required"',
    );

    const messages = [...codes, "restart_required"].map((code) =>
      grokDesktopSyncMessage({ code }, t),
    );
    expect(new Set(messages).size).toBe(messages.length);
    expect(messages.join()).not.toContain("failed");
  });

  it("shows the backend's reason when the sync failed", () => {
    expect(grokDesktopSyncMessage({ code: "failed", detail: "boom" }, t)).toBe(
      "notifications.grokBuildDesktop.failed|boom",
    );
  });
});
