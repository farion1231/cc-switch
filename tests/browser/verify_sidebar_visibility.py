"""Real-browser verification for the Apps page sidebar visibility toggle.

Prerequisite:
  pnpm dev:renderer --host 127.0.0.1
  python tests/browser/verify_sidebar_visibility.py

Only the Tauri backend boundary is replaced with an in-memory/localStorage
implementation. The React app, settings hook, queries, styles and DOM are real.
"""

from __future__ import annotations

import glob
import json
import os
from pathlib import Path
from textwrap import dedent

from playwright.sync_api import Browser, BrowserContext, Page, expect, sync_playwright


ROOT = Path(__file__).resolve().parents[2]
SCREENSHOTS = ROOT / "tests" / "browser" / "screenshots" / "sidebar-visibility"
APP_URL = os.environ.get("CC_SWITCH_URL", "http://127.0.0.1:3000/")
APP_IDS = [
    "claude",
    "claude-desktop",
    "codex",
    "gemini",
    "grokbuild",
    "opencode",
    "openclaw",
    "hermes",
    "pi",
    "mcode",
    "kimi",
    "dsh",
    "agy",
    "omp",
    "copilot",
    "workbuddy",
    "codebuddy",
    "zcode",
    "qoder",
    "stepcode",
]


def chrome_executable() -> str | None:
    configured = os.environ.get("CC_SWITCH_CHROME")
    if configured:
        return configured
    patterns = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        os.path.join(
            os.environ.get("LOCALAPPDATA", ""),
            "ms-playwright",
            "chromium-*",
            "chrome-win64",
            "chrome.exe",
        ),
    ]
    for pattern in patterns:
        matches = sorted(glob.glob(pattern), reverse=True)
        if matches:
            return matches[0]
    return None


def init_script(initial_settings: dict, config: dict | None = None) -> str:
    return (
        dedent(
            r"""
            (() => {
              const initialSettings = __INITIAL_SETTINGS__;
              const config = __CONFIG__;
              localStorage.setItem("cc-switch-last-view", "apps");
              localStorage.setItem("cc-switch-theme", "dark");
              localStorage.setItem("language", "zh");
              let saved = null;
              try {
                saved = JSON.parse(localStorage.getItem("__probe_settings") || "null");
              } catch {}
              const state = {
                settings: saved || structuredClone(initialSettings),
                saveDelayMs: config.saveDelayMs || 0,
              };
              window.__probe = {
                settings: state.settings,
                saveCalls: 0,
                managedCalls: 0,
                getSettingsCalls: 0,
              };
              let nextCallback = 1;
              const callbacks = new Map();
              const emptyTool = (name) => ({
                name,
                version: null,
                latest_version: null,
                error: null,
                installed_but_broken: false,
                env_type: "windows",
                wsl_distro: null,
              });
              const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
              window.__TAURI_INTERNALS__ = {
                metadata: {
                  currentWindow: { label: "main" },
                  currentWebview: { label: "main" },
                },
                convertFileSrc: (path) => path,
                transformCallback: (cb, once = false) => {
                  const id = nextCallback++;
                  callbacks.set(id, { cb, once });
                  window[`_${id}`] = cb;
                  return id;
                },
                unregisterCallback: (id) => {
                  delete window[`_${id}`];
                  callbacks.delete(id);
                },
                invoke: async (cmd, args = {}) => {
                  switch (cmd) {
                    case "get_init_error":
                      return null;
                    case "get_settings":
                      window.__probe.getSettingsCalls++;
                      return structuredClone(state.settings);
                    case "save_settings": {
                      window.__probe.saveCalls++;
                      if (state.saveDelayMs > 0) await delay(state.saveDelayMs);
                      state.settings = {
                        ...state.settings,
                        ...args.settings,
                        managedApps: state.settings.managedApps,
                      };
                      window.__probe.settings = state.settings;
                      localStorage.setItem("__probe_settings", JSON.stringify(state.settings));
                      return true;
                    }
                    case "set_app_managed": {
                      window.__probe.managedCalls++;
                      const current = state.settings.managedApps || __APP_IDS__;
                      const next = args.managed
                        ? [...new Set([...current, args.app])]
                        : current.filter((app) => app !== args.app);
                      state.settings = { ...state.settings, managedApps: next };
                      window.__probe.settings = state.settings;
                      localStorage.setItem("__probe_settings", JSON.stringify(state.settings));
                      return { changed: true, exitedRouteMode: false };
                    }
                    case "plugin:event|listen":
                      return nextCallback++;
                    case "update_tray_menu":
                      return true;
                    case "get_tool_versions":
                      return (args.tools || []).map(emptyTool);
                    case "get_install_manager_availability":
                      return {};
                    case "get_preferred_tool_installation":
                      return {
                        supported: true,
                        path: null,
                        disabled_paths: [],
                        selected_path: null,
                        selected_real_path: null,
                        selection: "unavailable",
                      };
                    case "get_agy_desktop_status":
                    case "get_grokbuild_desktop_status":
                    case "get_dsh_desktop_status":
                    case "get_opencode_desktop_status":
                      return {
                        supported: true,
                        installed: false,
                        version: null,
                        installPath: null,
                        dataDirExists: false,
                      };
                    case "get_official_claude_desktop_installation":
                    case "get_official_workbuddy_installation":
                      return null;
                    case "get_config_status":
                      return { exists: false, path: "" };
                    case "is_desktop_app_installed":
                      return false;
                    case "get_claude_desktop_status":
                      return { supported: true, installed: false, configured: false };
                    case "get_app_config_dir_override":
                      return null;
                    case "is_portable_mode":
                      return false;
                    case "get_auto_update_status":
                      return { available: false, downloading: false, ready: false };
                    case "check_env_conflicts":
                    case "get_tool_installation_reports":
                    case "list_tool_installations":
                      return [];
                    default:
                      return null;
                  }
                },
              };
              window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
            })();
            """
        )
        .replace("__INITIAL_SETTINGS__", json.dumps(initial_settings, ensure_ascii=False))
        .replace("__CONFIG__", json.dumps(config or {}, ensure_ascii=False))
        .replace("__APP_IDS__", json.dumps(APP_IDS, ensure_ascii=False))
    )


def base_settings() -> dict:
    return {
        "showInTray": True,
        "minimizeToTrayOnClose": True,
        "language": "zh",
        "onboardingTourSeen": True,
        "setupTourSeen": True,
        "firstRunNoticeConfirmed": True,
        "newLayoutNoticeConfirmed": True,
        "whatsNewSeenVersion": "4.0.65",
        "autoUpdateEnabled": False,
        "checkToolUpdatesOnStartup": False,
    }


def open_app(
    browser: Browser,
    settings: dict,
    *,
    save_delay_ms: int = 0,
    codex_enabled: bool = True,
) -> tuple[BrowserContext, Page, list[str]]:
    context = browser.new_context(
        viewport={"width": 1500, "height": 1000},
        color_scheme="dark",
    )
    context.route("**/favicon.ico", lambda route: route.fulfill(status=204))
    page = context.new_page()
    errors: list[str] = []
    page.on(
        "console",
        lambda msg: errors.append(f"{msg.type}: {msg.text} @ {msg.location.get('url', '')}")
        if msg.type == "error"
        else None,
    )
    page.on("pageerror", lambda error: errors.append(f"pageerror: {error}"))
    page.add_init_script(
        init_script(settings, {"saveDelayMs": save_delay_ms})
    )
    page.goto(APP_URL, wait_until="domcontentloaded")
    page.locator('[data-tool-row="codex"]').wait_for(state="visible", timeout=15_000)
    page.wait_for_function("window.__probe.getSettingsCalls > 0", timeout=15_000)
    if codex_enabled:
        expect(page.locator('[data-tool-row="codex"]').get_by_role("switch")).to_be_enabled()
    return context, page, errors


def screenshot(page: Page, name: str) -> None:
    SCREENSHOTS.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(SCREENSHOTS / name), full_page=True)


def row(page: Page, app: str):
    return page.locator(f'[data-tool-row="{app}"]')


def main() -> None:
    executable = chrome_executable()
    if not executable:
        raise RuntimeError("No Chrome/Chromium executable found; set CC_SWITCH_CHROME")

    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(
            headless=True,
            executable_path=executable,
        )
        try:
            # 1. Happy path: rest → hover → hide pending/saved → reload → restore.
            context, page, errors = open_app(
                browser,
                base_settings(),
                save_delay_ms=1_200,
            )
            sidebar = page.get_by_role("navigation", name="主导航")
            codex_row = row(page, "codex")
            gemini_row = row(page, "gemini")
            codex_switch = codex_row.get_by_role("switch", name="启用 Codex")
            hide_codex = codex_row.get_by_role("button", name="在侧栏隐藏 Codex")
            expect(sidebar.get_by_role("button", name="Codex", exact=True)).to_have_count(1)
            expect(codex_switch).to_be_checked()
            assert hide_codex.evaluate("(el) => getComputedStyle(el).opacity") == "0"
            switch_before = codex_switch.bounding_box()
            assert switch_before is not None
            screenshot(page, "01-apps-at-rest.png")

            codex_row.hover()
            page.wait_for_function(
                """() => getComputedStyle(
                    document.querySelector('[data-tool-row="codex"] button[aria-label="在侧栏隐藏 Codex"]')
                ).opacity === "1\""""
            )
            switch_after = codex_switch.bounding_box()
            eye_box = hide_codex.bounding_box()
            assert switch_after is not None and eye_box is not None
            assert abs(switch_after["x"] - switch_before["x"]) < 0.5
            assert abs(switch_after["y"] - switch_before["y"]) < 0.5
            assert eye_box["width"] >= 24 and eye_box["height"] >= 24
            assert "lucide-eye" in (hide_codex.locator("svg").get_attribute("class") or "")
            screenshot(page, "02-codex-hover-eye.png")

            hide_codex.click()
            show_codex = codex_row.get_by_role("button", name="在侧栏显示 Codex")
            expect(show_codex).to_be_disabled()
            expect(gemini_row.get_by_role("button", name="在侧栏隐藏 Gemini CLI")).to_be_disabled()
            page.wait_for_function("window.__probe.saveCalls >= 1")
            screenshot(page, "03-codex-hide-saving.png")
            page.wait_for_function(
                "window.__probe.settings.visibleApps && window.__probe.settings.visibleApps.codex === false"
            )
            expect(show_codex).to_be_enabled()
            expect(codex_switch).to_be_checked()
            expect(sidebar.get_by_role("button", name="Codex", exact=True)).to_have_count(0)
            expect(sidebar.get_by_role("button", name="Gemini CLI", exact=True)).to_have_count(1)
            expect(show_codex).to_have_css("opacity", "1")
            assert "lucide-eye-off" in (show_codex.locator("svg").get_attribute("class") or "")
            probe = page.evaluate("window.__probe")
            assert probe["managedCalls"] == 0
            assert probe["saveCalls"] == 1
            screenshot(page, "04-codex-hidden.png")

            page.reload(wait_until="domcontentloaded")
            codex_row = row(page, "codex")
            codex_row.wait_for(state="visible")
            page.wait_for_function(
                "window.__probe.getSettingsCalls > 0 && window.__probe.settings.visibleApps.codex === false"
            )
            show_after_reload = codex_row.get_by_role("button", name="在侧栏显示 Codex")
            expect(show_after_reload).to_be_enabled()
            expect(codex_row.get_by_role("switch", name="启用 Codex")).to_be_checked()
            expect(sidebar.get_by_role("button", name="Codex", exact=True)).to_have_count(0)
            assert show_after_reload.evaluate("(el) => getComputedStyle(el).opacity") == "1"
            screenshot(page, "05-codex-hidden-after-reload.png")

            show_after_reload.click()
            page.wait_for_function(
                "window.__probe.settings.visibleApps && window.__probe.settings.visibleApps.codex === true"
            )
            hide_after_restore = codex_row.get_by_role("button", name="在侧栏隐藏 Codex")
            expect(hide_after_restore).to_be_enabled()
            expect(codex_row.get_by_role("switch", name="启用 Codex")).to_be_checked()
            expect(sidebar.get_by_role("button", name="Codex", exact=True)).to_have_count(1)
            page.mouse.move(900, 20)
            page.wait_for_function(
                """() => getComputedStyle(
                    document.querySelector('[data-tool-row="codex"] button[aria-label="在侧栏隐藏 Codex"]')
                ).opacity === "0\""""
            )
            assert page.evaluate("window.__probe.managedCalls") == 0
            assert not errors, errors
            screenshot(page, "06-codex-restored.png")
            context.close()

            # 2. Disabled app and last-visible guards.
            settings = base_settings()
            settings["managedApps"] = [app for app in APP_IDS if app != "hermes"]
            settings["visibleApps"] = {app: app == "codex" for app in APP_IDS}
            context, page, errors = open_app(browser, settings, codex_enabled=False)
            sidebar = page.get_by_role("navigation", name="主导航")
            codex_row = row(page, "codex")
            gemini_row = row(page, "gemini")
            hermes_row = row(page, "hermes")
            codex_eye = codex_row.get_by_role("button", name="在侧栏隐藏 Codex")
            codex_switch = codex_row.get_by_role("switch", name="启用 Codex")
            gemini_eye = gemini_row.get_by_role("button", name="在侧栏显示 Gemini CLI")
            gemini_switch = gemini_row.get_by_role("switch", name="启用 Gemini CLI")
            hermes_eye = hermes_row.get_by_role("button", name="在侧栏显示 Hermes")
            hermes_switch = hermes_row.get_by_role("switch", name="启用 Hermes")

            expect(codex_eye).to_be_disabled()
            expect(codex_switch).to_be_disabled()
            expect(codex_switch).to_be_checked()
            expect(gemini_eye).to_be_enabled()
            expect(gemini_switch).to_be_checked()
            expect(hermes_eye).to_be_disabled()
            expect(hermes_switch).not_to_be_checked()
            expect(hermes_switch).to_be_enabled()
            codex_eye.evaluate("(el) => el.click()")
            page.wait_for_timeout(200)
            assert page.evaluate("window.__probe.saveCalls") == 0
            assert page.evaluate("window.__probe.settings.visibleApps.codex") is True
            screenshot(page, "07-last-visible-and-disabled.png")

            gemini_eye.click()
            page.wait_for_function(
                "window.__probe.settings.visibleApps && window.__probe.settings.visibleApps.gemini === true"
            )
            expect(sidebar.get_by_role("button", name="Gemini CLI", exact=True)).to_have_count(1)
            expect(sidebar.get_by_role("button", name="Codex", exact=True)).to_have_count(1)
            expect(codex_row.get_by_role("button", name="在侧栏隐藏 Codex")).to_be_enabled()
            expect(gemini_row.get_by_role("button", name="在侧栏隐藏 Gemini CLI")).to_be_enabled()
            page.mouse.move(900, 20)
            page.wait_for_function(
                """() => getComputedStyle(
                    document.querySelector('[data-tool-row="gemini"] button[aria-label="在侧栏隐藏 Gemini CLI"]')
                ).opacity === "0\""""
            )
            assert page.evaluate("window.__probe.managedCalls") == 0
            assert not errors, errors
            screenshot(page, "08-second-app-restored.png")
            context.close()
        finally:
            browser.close()

    print(f"PASS: sidebar visibility browser flow; screenshots: {SCREENSHOTS}")


if __name__ == "__main__":
    main()
