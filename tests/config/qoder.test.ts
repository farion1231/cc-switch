import { afterEach, describe, expect, it, vi } from "vitest";
import { qoderEdition, qoderToolId } from "@/config/qoder";
import { getInstallChannels } from "@/components/apps/installCommands";
import { uninstallCommandsFor } from "@/components/apps/toolUninstallCommands";

describe("Qoder edition selection", () => {
  afterEach(() => vi.restoreAllMocks());

  it.each(["zh", "zh-CN", "zh-TW", "zh-Hant"])(
    "defaults %s to China",
    (language) => {
      expect(qoderEdition(undefined, language)).toBe("cn");
    },
  );

  it.each(["en", "ja", "tr"])("defaults %s to international", (language) => {
    expect(qoderEdition(undefined, language)).toBe("global");
  });

  it("keeps a manual choice when the language changes", () => {
    expect(qoderEdition({ qoderEdition: "global", language: "zh" })).toBe(
      "global",
    );
    expect(qoderEdition({ qoderEdition: "cn", language: "en" })).toBe("cn");
  });

  it("maps each edition to its CLI tool", () => {
    expect(qoderToolId("global")).toBe("qoder");
    expect(qoderToolId("cn")).toBe("qodercn");
  });

  it.each(["qoder", "qodercn"] as const)(
    "uses official PowerShell and CMD scripts in the %s Windows install instructions",
    (tool) => {
      const channels = getInstallChannels(tool, "windows");
      const psCommand =
        channels.find((channel) => channel.name === "PowerShell")?.command ??
        "";
      const cmdCommand =
        channels.find((channel) => channel.name === "Command Prompt (CMD)")
          ?.command ?? "";
      expect(psCommand).toBe(
        tool === "qoder"
          ? "irm https://qoder.com/install.ps1 | iex"
          : "irm https://qoder.cn/install.ps1 | iex",
      );
      expect(cmdCommand).toBe(
        tool === "qoder"
          ? "curl -fsSL https://qoder.com/install.cmd -o install.cmd && install.cmd"
          : "curl -fsSL https://qoder.cn/install.cmd -o install.cmd && install.cmd",
      );
    },
  );

  it.each(["qoder", "qodercn"] as const)(
    "pairs %s install and uninstall commands",
    (tool) => {
      const install =
        getInstallChannels(tool, "macos").find(
          (channel) => channel.method === "curl",
        )?.command ?? "";
      const uninstall = uninstallCommandsFor(
        "npm",
        () => "windows",
        tool,
      ).filter(
        (command) => command.tool === "qoder" || command.tool === "qodercn",
      );
      expect(uninstall).toHaveLength(1);
      expect(uninstall[0].tool).toBe(tool);
      expect(uninstall[0].command).toContain(
        tool === "qoder" ? "@qoder-ai/qodercli" : "@qodercn-ai/qoderclicn",
      );
      expect(install).toContain(
        tool === "qoder"
          ? "https://qoder.com/install"
          : "https://qoder.cn/install",
      );
      expect(install).not.toContain(
        tool === "qoder" ? "qoder.cn" : "https://qoder.com/install",
      );
    },
  );
});
