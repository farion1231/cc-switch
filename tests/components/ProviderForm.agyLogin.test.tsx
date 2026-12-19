import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { PresetStepContext } from "@/components/providers/forms/presetStep";
import { settingsApi } from "@/lib/api/settings";
import { officialAuthTargetForPreset } from "@/lib/authBinding";
import type { Settings } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";

const platform = vi.hoisted(() => ({
  mac: false,
  linux: false,
  windows: false,
}));

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMac: () => platform.mac,
  isLinux: () => platform.linux,
  isWindows: () => platform.windows,
}));

vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea readOnly value={value} />
  ),
}));

vi.mock("@/components/providers/forms/hooks", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/providers/forms/hooks")>();
  const signedOut = {
    isAuthenticated: false,
    isStatusSuccess: true,
    accounts: [],
  };
  return {
    ...actual,
    useCopilotAuth: () => signedOut,
    useCodexOauth: () => signedOut,
    useXaiOauth: () => signedOut,
  };
});

function renderLogin(
  env: Record<string, string> = {},
  appId: "agy" | "gemini" = "agy",
  category: "official" | "custom" = "custom",
) {
  const onSubmit = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId={appId}
        providerId="default"
        submitLabel="save-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        initialData={{
          name: "Imported login",
          category,
          settingsConfig: {
            env,
            config: { model: { name: "Gemini 3.8 Flash (High)" } },
          },
        }}
      />
    </QueryClientProvider>,
  );
  return onSubmit;
}

describe("Antigravity login and API authentication", () => {
  it("saves an imported login after changing its model without a missing-key warning", async () => {
    // 导入的登录卡一律是 official（agy_config 导入时设定）
    const onSubmit = renderLogin({}, "agy", "official");
    fireEvent.change(screen.getByDisplayValue("Gemini 3.8 Flash (High)"), {
      target: { value: "Gemini 3.8 Flash (Low)" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).not.toBeInTheDocument();
    const settings = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(settings.config.model.name).toBe("Gemini 3.8 Flash (Low)");
    expect(settings.env.GEMINI_API_KEY).toBeUndefined();
    expect(settings.env.GOOGLE_GEMINI_BASE_URL).toBeUndefined();
  });

  it("saves a Google API key without requiring a custom endpoint", async () => {
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).not.toBeInTheDocument();
  });

  it("warns when a non-official card has no API key", async () => {
    // 不填 Key 的登录模式就是官方卡，非官方卡必须带 Key
    const onSubmit = renderLogin();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("still warns when a custom endpoint has no API key", async () => {
    const onSubmit = renderLogin({
      GOOGLE_GEMINI_BASE_URL: "https://relay.example",
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("preserves Gemini CLI custom-provider validation", async () => {
    const onSubmit = renderLogin({}, "gemini");
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", {
        name: "providerForm.softValidation.saveAnyway",
      }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it.each(["agy", "gemini"] as const)(
    "preserves typed slashes in the %s custom endpoint input and saves them",
    async (appId) => {
      const user = userEvent.setup();
      const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" }, appId);
      const input = document.getElementById("baseUrl") as HTMLInputElement;
      expect(input).toBeTruthy();

      await user.type(input, "https://api.example.com/v1");
      expect(input.value).toBe("https://api.example.com/v1");

      await user.type(input, "/");
      expect(input.value).toBe("https://api.example.com/v1/");

      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
      const settings = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
      expect(settings.env.GOOGLE_GEMINI_BASE_URL).toBe(
        "https://api.example.com/v1/",
      );
    },
  );
});

describe("Antigravity WSL mode official card form", () => {
  afterEach(() => {
    platform.mac = false;
    platform.linux = false;
    platform.windows = false;
    vi.restoreAllMocks();
  });

  function renderAgyForm(options: {
    agyConfigDir?: string;
    initialData?: React.ComponentProps<typeof ProviderForm>["initialData"];
    providerId?: string;
  }) {
    const settings = {
      agyConfigDir: options.agyConfigDir ?? "",
    } as Settings;
    vi.spyOn(settingsApi, "get").mockResolvedValue(settings);
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(["settings"], settings);
    const onSubmit = vi.fn();
    const onManageAuthAccounts = vi.fn();
    const onAccountLoginChange = vi.fn();

    render(
      <QueryClientProvider client={queryClient}>
        <ProviderForm
          appId="agy"
          providerId={options.providerId}
          submitLabel="save-provider"
          onSubmit={onSubmit}
          onCancel={vi.fn()}
          initialData={options.initialData}
          onManageAuthAccounts={onManageAuthAccounts}
          onAccountLoginChange={onAccountLoginChange}
        />
      </QueryClientProvider>,
    );

    return { onSubmit, onManageAuthAccounts, onAccountLoginChange };
  }

  it("allows adding an official card without forcing Windows Auth Center when agyConfigDir points into WSL", async () => {
    platform.windows = true;
    const { onSubmit, onAccountLoginChange } = renderAgyForm({
      agyConfigDir: "\\\\wsl.localhost\\Ubuntu-24.04\\home\\alice\\.gemini",
    });

    fireEvent.click(screen.getByRole("button", { name: "Google Official" }));

    expect(
      screen.getByRole("button", { name: "save-provider" }),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: /前往授权中心|Auth Center/i }),
    ).not.toBeInTheDocument();
    expect(onAccountLoginChange).not.toHaveBeenCalledWith(true);

    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(onSubmit.mock.calls[0][0].presetCategory).toBe("official");
    expect(onSubmit.mock.calls[0][0].meta?.authBinding).toBeUndefined();
  });

  it("routes adding an official card to Windows Auth Center when agyConfigDir is local", () => {
    platform.windows = true;
    const { onManageAuthAccounts, onAccountLoginChange } = renderAgyForm({
      agyConfigDir: "",
    });

    fireEvent.click(screen.getByRole("button", { name: "Google Official" }));

    expect(onAccountLoginChange).toHaveBeenCalledWith(true);
    expect(
      screen.queryByRole("button", { name: "save-provider" }),
    ).not.toBeInTheDocument();
    const manageButton = screen.getByRole("button", {
      name: /前往授权中心|provider\.form\.officialManaged\.goToAuthCenter/i,
    });
    fireEvent.click(manageButton);
    expect(onManageAuthAccounts).toHaveBeenCalledWith("agy_oauth");
  });

  it("hides OfficialAccountManagedInfo when editing an official card in WSL mode, and shows it locally", async () => {
    platform.windows = true;
    const initialData: React.ComponentProps<
      typeof ProviderForm
    >["initialData"] = {
      name: "Antigravity Official",
      category: "official",
      settingsConfig: {
        env: {},
        config: { model: { name: "Gemini 3.8 Flash (High)" } },
      },
    };

    const { onSubmit } = renderAgyForm({
      providerId: "agy-official-1",
      agyConfigDir: "\\\\wsl.localhost\\Ubuntu-24.04\\home\\alice\\.gemini",
      initialData,
    });

    expect(
      screen.queryByText(/未绑定官方账号|officialManaged\.unboundAccount/i),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: /前往授权中心|officialManaged\.manageButton/i,
      }),
    ).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(onSubmit.mock.calls[0][0].meta?.authBinding).toBeUndefined();

    // Control: local Windows mode still renders OfficialAccountManagedInfo and Auth Center CTA.
    renderAgyForm({
      providerId: "agy-official-2",
      agyConfigDir: "",
      initialData,
    });
    expect(
      screen.getByRole("button", {
        name: /前往授权中心|officialManaged\.manageButton/i,
      }),
    ).toBeInTheDocument();
  });

  it("keeps two-step preset picking in the form instead of opening Auth Center in WSL mode", async () => {
    platform.windows = true;
    expect(
      officialAuthTargetForPreset("agy", "official", false, true),
    ).toBeNull();
    expect(officialAuthTargetForPreset("agy", "official", false, false)).toBe(
      "agy_oauth",
    );

    const openAuthCenter = vi.fn();
    const settings = {
      agyConfigDir: "\\\\wsl.localhost\\Ubuntu-24.04\\home\\alice\\.gemini",
    } as Settings;
    vi.spyOn(settingsApi, "get").mockResolvedValue(settings);
    const queryClient = createTestQueryClient();
    queryClient.setQueryData(["settings"], settings);

    function TwoStepAgyAdd() {
      const [step, setStep] = useState<"pick" | "form">("pick");
      const [host, setHost] = useState<HTMLDivElement | null>(null);
      return (
        <QueryClientProvider client={queryClient}>
          <PresetStepContext.Provider
            value={{
              appId: "agy",
              step,
              setStep,
              host,
              openAuthCenter,
              registerSelector: () => () => undefined,
            }}
          >
            {step === "pick" && <div data-testid="pick-host" ref={setHost} />}
            <ProviderForm
              appId="agy"
              submitLabel="save-provider"
              onSubmit={vi.fn()}
              onCancel={vi.fn()}
            />
          </PresetStepContext.Provider>
        </QueryClientProvider>
      );
    }

    render(<TwoStepAgyAdd />);
    await screen.findByTestId("pick-host");
    fireEvent.click(screen.getByRole("button", { name: "Google Official" }));

    expect(openAuthCenter).not.toHaveBeenCalled();
    expect(
      await screen.findByRole("button", { name: "save-provider" }),
    ).toBeInTheDocument();
  });
});
