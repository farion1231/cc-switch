import { describe, expect, it } from "vitest";
import { createInstance, type TFunction } from "i18next";
import de from "@/i18n/locales/de.json";
import { skillErrorReason } from "@/lib/errors/skillErrorParser";

const t = ((key: string, options?: Record<string, unknown>) =>
  options && Object.keys(options).length
    ? `${key}:${JSON.stringify(options)}`
    : key) as unknown as TFunction;

describe("skillErrorReason", () => {
  it("uses the HTTP explanation for rate-limited downloads", () => {
    const error = JSON.stringify({
      code: "DOWNLOAD_FAILED",
      context: { status: "403" },
      suggestion: "http403",
    });
    expect(skillErrorReason(error, t)).toBe("skills.error.http403");
  });

  it("explains token problems instead of a bare HTTP status (#9666)", () => {
    for (const suggestion of [
      "http401Token",
      "http403Token",
      "http404Token",
      "httpAuthRequired",
    ]) {
      const error = JSON.stringify({
        code: "DOWNLOAD_FAILED",
        context: { status: "401" },
        suggestion,
      });
      expect(skillErrorReason(error, t)).toBe(`skills.error.${suggestion}`);
    }
  });

  it("uses the error code text with its context otherwise", () => {
    const error = JSON.stringify({
      code: "DOWNLOAD_TIMEOUT",
      context: { owner: "a", name: "b", timeout: "60" },
      suggestion: "checkNetwork",
    });
    expect(skillErrorReason(error, t)).toBe(
      'skills.error.downloadTimeout:{"owner":"a","name":"b","timeout":"60"}',
    );
  });

  it("tells an oversized download apart from the extraction limit", () => {
    // #8421：下载体超限曾复用 ARCHIVE_TOO_LARGE，被说成「解压后超过上限」
    const error = JSON.stringify({
      code: "ARCHIVE_DOWNLOAD_TOO_LARGE",
      context: { limit_mb: "512" },
    });
    expect(skillErrorReason(error, t)).toBe(
      'skills.error.archiveDownloadTooLarge:{"limit_mb":"512"}',
    );
  });

  it("renders submodule failures in German and keeps internal diagnostics out of the message", async () => {
    const i18n = createInstance();
    await i18n.init({ lng: "de", resources: { de: { translation: de } } });
    const messages = de.skills.error;
    const host = "git.example.org";
    const context = { host, reason: "Internal diagnostic" };
    for (const [code, expected] of [
      ["SUBMODULE_LOAD_FAILED", messages.submoduleLoadFailed],
      ["SUBMODULE_CONFIG_INVALID", messages.submoduleConfigInvalid],
      ["SUBMODULE_LIMIT_EXCEEDED", messages.submoduleLimitExceeded],
      [
        "SUBMODULE_HOST_UNCONFIGURED",
        messages.submoduleHostUnconfigured.replace("{{host}}", host),
      ],
      ["SUBMODULE_TREE_UNAVAILABLE", messages.submoduleTreeUnavailable],
    ]) {
      const error = JSON.stringify({ code, context });
      expect(skillErrorReason(error, i18n.t)).toBe(expected);
    }
    const stalled = JSON.stringify({
      code: "DOWNLOAD_STALLED",
      context: { owner: "example", name: "child", timeout: "60" },
    });
    expect(skillErrorReason(stalled, i18n.t)).toBe(
      "Download des Repositorys example/child abgebrochen: 60 s lang keine Daten empfangen",
    );
  });

  it("keeps the first line of an unstructured error", () => {
    expect(skillErrorReason("connection reset\nstack…", t)).toBe(
      "connection reset",
    );
    expect(skillErrorReason("", t)).toBe("common.error");
  });
});
