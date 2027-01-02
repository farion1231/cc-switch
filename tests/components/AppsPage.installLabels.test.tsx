import { act, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createInstance } from "i18next";
import { I18nextProvider } from "react-i18next";
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";
import { expect, it, vi } from "vitest";
import { getInstallChannels } from "@/components/apps/installCommands";
import { LANGUAGES } from "@/i18n/languages";
import { mocks, mountApps } from "./appsPageTestHelpers";
import { InstallCommandsDialog } from "@/components/apps/InstallCommandsDialog";

it.each([
  ["opencode", "linux", ["cliBinaries", "desktopDownloads"]],
  ["zcode", "macos", ["desktopDownloads"]],
  ["openclaw", "macos", ["installFromSource"]],
  ["dsh", "linux", ["npxWebUi", "runFromSource"]],
  ["hermes", "windows", ["desktopMsix"]],
  ["claude", "windows", ["commandPrompt"]],
] as const)(
  "localizes only descriptive labels for %s on %s",
  (app, platform, keys) => {
    expect(
      getInstallChannels(app, platform).flatMap((channel) =>
        channel.labelKey ? [channel.labelKey] : [],
      ),
    ).toEqual(keys);
  },
);

it.each([
  ["qoder", "https://docs.qoder.com/cli/installation"],
  ["qodercn", "https://docs.qoder.cn/cli/installation"],
] as const)(
  "uses CMD on Windows x64 and the regional ARM64 guide for %s",
  (app, url) => {
    try {
      vi.stubEnv("TAURI_ENV_ARCH", "x86_64");
      expect(getInstallChannels(app, "windows")).toContainEqual(
        expect.objectContaining({ method: "cmd", labelKey: "commandPrompt" }),
      );
      vi.stubEnv("TAURI_ENV_ARCH", "aarch64");
      expect(getInstallChannels(app, "windows")).toEqual([
        { name: "Windows ARM64", guide: url },
      ]);
    } finally {
      vi.unstubAllEnvs();
    }
  },
);

it("distinguishes installation, launch and download labels in Chinese and English", () => {
  expect(zh.appsPage.installChannelLabels).toMatchObject({
    cliBinaries: "CLI 可执行文件",
    desktopDownloads: "桌面版下载",
    installFromSource: "从源码安装",
    runFromSource: "从源码运行",
    desktopMsix: "桌面版（MSIX）",
    npxWebUi: "npx（启动 Web 界面）",
    commandPrompt: "命令提示符（CMD）",
  });
  expect(en.appsPage.installChannelLabels).toMatchObject({
    cliBinaries: "CLI binaries",
    desktopDownloads: "Desktop downloads",
    installFromSource: "Install from source",
    runFromSource: "Run from source",
    desktopMsix: "Desktop (MSIX)",
    npxWebUi: "npx (Launch Web UI)",
    commandPrompt: "Command Prompt (CMD)",
  });
});

it("translates the open installer without changing the selected app, commands or links", async () => {
  const user = userEvent.setup();
  const i18n = createInstance();
  await i18n.init({ lng: "zh", fallbackLng: false, resources: {} });
  const onInstall = vi.fn();
  mountApps(() => (
    <I18nextProvider i18n={i18n}>
      <InstallCommandsDialog
        initialTool="dsh"
        onClose={() => {}}
        onInstall={onInstall}
        isInstallBusy={() => false}
        isInstallQueued={() => false}
        toolVersionByName={
          new Map([
            [
              "dsh",
              {
                name: "dsh",
                version: null,
                latest_version: null,
                installed_but_broken: false,
                env_type: "windows",
                wsl_distro: null,
                update_blocked_by_node: null,
                error: null,
              },
            ],
          ])
        }
      />
    </I18nextProvider>
  ));
  const dialog = within(screen.getByRole("dialog"));
  expect(
    dialog.queryByRole("button", { name: "appsPage.installOfficialSite" }),
  ).toBeNull();
  const desktop = dialog.getByRole("button", {
    name: "appsPage.installDownloadPage DeepSeek Harness Desktop",
  });
  await user.click(desktop);
  expect(mocks.openExternal).toHaveBeenLastCalledWith(
    "https://www.deepseek.com/en/harness/",
  );
  const copy = dialog.getByRole("button", { name: "common.copy npx (Web UI)" });
  // With no resources loaded, use the catalog names, including for accessible actions.
  expect(dialog.getByText("From source")).toBeVisible();
  await user.click(copy);
  expect(mocks.copyText).toHaveBeenCalledWith("npx @deepseek-ai/dsh web");
  const guide = dialog.getByRole("button", {
    name: "appsPage.installDownload From source",
  });
  await user.click(guide);
  expect(mocks.openExternal).toHaveBeenCalledWith(
    "https://github.com/deepseek-ai/deepseek-harness#run-from-source",
  );
  const checks = mocks.getInstallManagerAvailability.mock.calls.length;
  for (const { id } of LANGUAGES) {
    const { default: locale } = await import(
      `../../src/i18n/locales/${id}.json`
    );
    i18n.addResourceBundle(id, "translation", locale);
    await act(async () => {
      await i18n.changeLanguage(id);
    });
    const labels = locale.appsPage.installChannelLabels;
    expect(dialog.getByText(labels.runFromSource)).toBeVisible();
    expect(dialog.getByText(labels.npxWebUi)).toBeVisible();
    expect(dialog.getByText("npm")).toBeVisible();
    expect(copy).toHaveAccessibleName(
      `${locale.common.copy} ${labels.npxWebUi}`,
    );
    await user.click(copy);
    expect(mocks.copyText).toHaveBeenLastCalledWith("npx @deepseek-ai/dsh web");
    expect(guide).toHaveAccessibleName(
      `${locale.appsPage.installDownload} ${labels.runFromSource}`,
    );
    await user.click(guide);
    expect(mocks.openExternal).toHaveBeenLastCalledWith(
      "https://github.com/deepseek-ai/deepseek-harness#run-from-source",
    );
  }
  expect(mocks.getInstallManagerAvailability).toHaveBeenCalledTimes(checks);
  expect(onInstall).not.toHaveBeenCalled();
});

it("uses updated Grok Build install commands on Windows, macOS, and Linux", () => {
  expect(getInstallChannels("grok", "windows")).toContainEqual({
    name: "PowerShell",
    method: "powershell",
    command: "irm https://grok.com/product/build/install.ps1 | iex",
  });
  for (const platform of ["macos", "linux"] as const) {
    const curl = getInstallChannels("grok", platform).find(
      (channel) => channel.method === "curl",
    );
    expect(curl?.command).toContain("https://x.ai/cli/unified/install.sh");
    expect(curl?.command).not.toContain("https://x.ai/cli/install.sh");
  }
});
