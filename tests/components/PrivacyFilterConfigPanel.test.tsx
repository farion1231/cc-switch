import { StrictMode } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import i18n from "i18next";
import {
  afterAll,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import en from "@/i18n/locales/en.json";
import { TooltipProvider } from "@/components/ui/tooltip";
import { PrivacyFilterConfigPanel } from "@/components/settings/PrivacyFilterConfigPanel";
import { discardUnsavedChanges, hasUnsavedChanges } from "@/lib/unsavedChanges";
import type {
  PrivacyBuiltinRuleInfo,
  PrivacyFilterConfig,
  PrivacyFilterPreviewResult,
} from "@/lib/api/settings";
import { server } from "../msw/server";

const TAURI_ENDPOINT = "http://tauri.local";

const BUILTIN_FIXTURES: PrivacyBuiltinRuleInfo[] = [
  {
    id: "pii:email",
    category: "pii",
    name: "Email",
    description: "Email addresses",
    defaultPattern: "[A-Za-z0-9._%+\\-]+@[A-Za-z0-9.\\-]+\\.[A-Za-z]{2,}",
    keywords: [],
    placeholderKind: "email",
  },
  {
    id: "secret:context-secret",
    category: "secret",
    name: "Context Secret",
    description: "Values following password/token assignments",
    defaultPattern: "(password|token)=([^\\s]+)",
    keywords: [],
    placeholderKind: "secret",
  },
  {
    id: "gitleaks:1password-secret-key",
    category: "gitleaks",
    name: "1password-secret-key",
    description: "Uncovered a possible 1Password secret key.",
    defaultPattern: "A3-[A-Z0-9]{6}",
    keywords: ["a3-"],
    placeholderKind: "secret",
  },
];

function renderPanel() {
  return render(
    <StrictMode>
      <TooltipProvider delayDuration={0}>
        <PrivacyFilterConfigPanel />
      </TooltipProvider>
    </StrictMode>,
  );
}

describe("PrivacyFilterConfigPanel", () => {
  let savedConfig: PrivacyFilterConfig | null = null;
  const setConfigSpy = vi.fn();
  const previewConfigSpy = vi.fn();

  beforeAll(async () => {
    i18n.addResourceBundle("en", "translation", en, true, true);
    await i18n.changeLanguage("en");
  });

  afterAll(async () => {
    await i18n.changeLanguage("zh");
  });

  beforeEach(() => {
    savedConfig = null;
    setConfigSpy.mockReset();
    previewConfigSpy.mockReset();
    discardUnsavedChanges();

    server.use(
      http.post(`${TAURI_ENDPOINT}/get_privacy_filter_config`, () =>
        HttpResponse.json({
          enabled: false,
          filterToolResults: false,
          replaceWithSpaces: false,
          customRules: [],
          builtinOverrides: {},
        }),
      ),
      http.post(`${TAURI_ENDPOINT}/get_privacy_filter_builtin_rules`, () =>
        HttpResponse.json(BUILTIN_FIXTURES),
      ),
      http.post(
        `${TAURI_ENDPOINT}/set_privacy_filter_config`,
        async ({ request }) => {
          const body = (await request.json()) as {
            config: PrivacyFilterConfig;
          };
          savedConfig = body.config;
          setConfigSpy(body.config);
          return HttpResponse.json(true);
        },
      ),
      http.post(
        `${TAURI_ENDPOINT}/preview_privacy_filter`,
        async ({ request }) => {
          const body = (await request.json()) as {
            config: PrivacyFilterConfig;
            sampleText: string;
          };
          previewConfigSpy(body.config);
          const errors: PrivacyFilterPreviewResult["errors"] = [];
          for (const rule of body.config.customRules ?? []) {
            if (rule.matchType === "regex" && rule.pattern === "[bad") {
              errors.push({
                ruleId: rule.id,
                isBuiltin: false,
                code: "invalidRegex",
                message: "unclosed character class",
              });
            }
            if (rule.matchType === "regex" && rule.pattern === "a*") {
              errors.push({
                ruleId: rule.id,
                isBuiltin: false,
                code: "regexMatchesEmpty",
                message: "Regex must not match empty text",
              });
            }
          }
          let redacted = body.sampleText;
          let count = 0;
          for (const rule of body.config.customRules ?? []) {
            if (
              rule.enabled &&
              rule.matchType === "keyword" &&
              rule.pattern &&
              redacted.includes(rule.pattern)
            ) {
              redacted = redacted
                .split(rule.pattern)
                .join(rule.replacement || "[REDACTED]");
              count += 1;
            }
          }
          return HttpResponse.json({ redacted, count, errors });
        },
      ),
    );
  });

  it("opens the rules editor even when the master switch is off and saves custom rules", async () => {
    const user = userEvent.setup();
    renderPanel();

    const manageButton = await screen.findByRole("button", {
      name: /manage rules/i,
    });
    expect(manageButton).toBeEnabled();

    await user.click(manageButton);
    expect(
      await screen.findByRole("heading", { name: /privacy filter rules/i }),
    ).toBeInTheDocument();

    // Add a custom keyword rule
    await user.click(screen.getByRole("button", { name: /add rule/i }));
    const keywordInput = screen.getByLabelText(/keyword/i);
    await user.type(keywordInput, "ProjectPhoenix");

    const replacementInput = screen.getByLabelText(/replacement placeholder/i);
    await user.type(replacementInput, "[[PROJECT]");

    // Type sample input and verify debounced preview output
    const sampleInput = screen.getByLabelText(/sample input/i);
    await user.type(sampleInput, "Check ProjectPhoenix now");

    await waitFor(() => {
      expect(screen.getByLabelText(/redacted output/i)).toHaveValue(
        "Check [PROJECT] now",
      );
    });

    // Save rules
    await user.click(screen.getByRole("button", { name: /^save$/i }));

    await waitFor(() => {
      expect(setConfigSpy).toHaveBeenCalledTimes(1);
    });
    expect(savedConfig?.customRules).toHaveLength(1);
    expect(savedConfig?.customRules?.[0]).toMatchObject({
      enabled: true,
      matchType: "keyword",
      pattern: "ProjectPhoenix",
      replacement: "[PROJECT]",
    });
  });

  it("blocks saving when a custom regex is invalid and shows inline error", async () => {
    const user = userEvent.setup();
    renderPanel();

    await user.click(
      await screen.findByRole("button", { name: /manage rules/i }),
    );
    await user.click(screen.getByRole("button", { name: /add rule/i }));

    // Empty pattern blocks save
    await user.click(screen.getByRole("button", { name: /^save$/i }));
    expect(await screen.findByText(/pattern cannot be empty/i)).toBeVisible();
    expect(setConfigSpy).not.toHaveBeenCalled();

    // Switch to regex mode and enter an invalid regex
    await user.click(screen.getByRole("button", { name: /^regex$/i }));
    const regexInput = screen.getByLabelText(/regular expression/i);
    await user.type(regexInput, "[[bad");

    await waitFor(() => {
      expect(
        screen.getByText(
          /invalid regular expression: unclosed character class/i,
        ),
      ).toBeInTheDocument();
    });

    await user.click(screen.getByRole("button", { name: /^save$/i }));
    expect(setConfigSpy).not.toHaveBeenCalled();

    // Empty-matching regex renders localized error by code
    await user.clear(regexInput);
    await user.type(regexInput, "a*");
    await waitFor(() => {
      expect(
        screen.getByText(/regular expression must not match empty text/i),
      ).toBeInTheDocument();
    });
  });

  it("does not mark unsaved changes for search/preview and marks on first edit", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(
      await screen.findByRole("button", { name: /manage rules/i }),
    ).toBeInTheDocument();
    // Modal is not mounted while closed
    expect(
      screen.queryByRole("heading", { name: /privacy filter rules/i }),
    ).not.toBeInTheDocument();
    expect(hasUnsavedChanges()).toBe(false);

    await user.click(screen.getByRole("button", { name: /manage rules/i }));
    expect(hasUnsavedChanges()).toBe(false);

    // Typing in sample preview must not mark dirty
    await user.type(screen.getByLabelText(/sample input/i), "hello world");
    expect(hasUnsavedChanges()).toBe(false);

    // Switching tabs, searching, filtering, and expanding read-only regex must not mark dirty
    await user.click(screen.getByRole("tab", { name: /built-in rules/i }));
    expect(hasUnsavedChanges()).toBe(false);

    const searchInput = screen.getByPlaceholderText(/search built-in rules/i);
    await user.type(searchInput, "email");
    await user.click(screen.getByRole("button", { name: /clear search/i }));
    await user.click(screen.getByRole("button", { name: /^personal data$/i }));
    const editButtons = screen.getAllByRole("button", { name: /edit rule/i });
    await user.click(editButtons[0]);
    expect(hasUnsavedChanges()).toBe(false);

    // First actual edit (toggling a built-in rule) marks dirty immediately
    const emailSwitch = screen.getByRole("switch", { name: "Email address" });
    await user.click(emailSwitch);
    expect(hasUnsavedChanges()).toBe(true);
  });

  it("browses, modifies, resets built-in rules, and confirms discard on dirty close", async () => {
    const user = userEvent.setup();
    renderPanel();

    await user.click(
      await screen.findByRole("button", { name: /manage rules/i }),
    );
    await user.click(screen.getByRole("tab", { name: /built-in rules/i }));

    // Built-in rules render and search filters them
    expect(await screen.findByText("Email address")).toBeInTheDocument();
    expect(screen.getByText("1password-secret-key")).toBeInTheDocument();

    const searchInput = screen.getByPlaceholderText(/search built-in rules/i);
    await user.type(searchInput, "1password");
    expect(screen.queryByText("Email address")).not.toBeInTheDocument();
    expect(screen.getByText("1password-secret-key")).toBeInTheDocument();

    // Clear search and disable email rule
    await user.click(screen.getByRole("button", { name: /clear search/i }));
    const emailSwitch = await screen.findByRole("switch", {
      name: "Email address",
    });
    expect(emailSwitch).toBeChecked();
    await user.click(emailSwitch);
    expect(emailSwitch).not.toBeChecked();
    expect(screen.getByText("Modified")).toBeInTheDocument();

    // Closing with unsaved changes shows discard confirmation
    await user.click(screen.getByRole("button", { name: /^cancel$/i }));
    expect(
      await screen.findByText(/discard unsaved changes/i),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^cancel$/i }));

    // Reset the modified rule clears dirty state and closes cleanly
    await user.click(screen.getByRole("button", { name: /reset to default/i }));
    expect(emailSwitch).toBeChecked();

    // Expand built-in email rule, edit its placeholder, and save end-to-end
    const editButtons = screen.getAllByRole("button", { name: /edit rule/i });
    await user.click(editButtons[0]);
    const builtinReplacement = screen.getByLabelText(
      /replacement placeholder/i,
    );
    await user.type(builtinReplacement, "[[WORK_EMAIL]");
    await user.click(screen.getByRole("button", { name: /^save$/i }));

    await waitFor(() => {
      expect(setConfigSpy).toHaveBeenCalledTimes(1);
    });
    expect(savedConfig?.builtinOverrides).toEqual({
      "pii:email": { replacement: "[WORK_EMAIL]" },
    });
    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: /privacy filter rules/i }),
      ).not.toBeInTheDocument();
    });
  });

  it("enables space replacement only when privacy filtering is on", async () => {
    const user = userEvent.setup();
    renderPanel();

    const spacesSwitch = await screen.findByRole("switch", {
      name: /replace all matches with spaces/i,
    });
    expect(spacesSwitch).toBeDisabled();
    expect(spacesSwitch).not.toBeChecked();
    await user.click(
      screen.getByRole("switch", { name: /enable privacy filter/i }),
    );
    expect(spacesSwitch).toBeEnabled();
    await user.click(spacesSwitch);
    await waitFor(() => {
      expect(savedConfig?.replaceWithSpaces).toBe(true);
    });
    expect(savedConfig?.enabled).toBe(true);
    expect(savedConfig?.filterToolResults).toBe(false);
  });

  it("keeps the loaded space mode when previewing and saving rules", async () => {
    server.use(
      http.post(`${TAURI_ENDPOINT}/get_privacy_filter_config`, () =>
        HttpResponse.json({
          enabled: true,
          filterToolResults: false,
          replaceWithSpaces: true,
        }),
      ),
    );
    const user = userEvent.setup();
    renderPanel();
    expect(
      await screen.findByRole("switch", {
        name: /replace all matches with spaces/i,
      }),
    ).toBeChecked();
    await user.click(screen.getByRole("button", { name: /manage rules/i }));
    await user.click(screen.getByRole("button", { name: /add rule/i }));
    await user.type(screen.getByLabelText(/keyword/i), "ProjectPhoenix");
    await user.type(screen.getByLabelText(/sample input/i), "ProjectPhoenix");
    await waitFor(() => {
      expect(previewConfigSpy).toHaveBeenCalledWith(
        expect.objectContaining({ replaceWithSpaces: true }),
      );
    });
    await user.click(screen.getByRole("button", { name: /^save$/i }));
    await waitFor(() => expect(savedConfig?.replaceWithSpaces).toBe(true));
    expect(savedConfig?.customRules?.[0].pattern).toBe("ProjectPhoenix");
  });
});
