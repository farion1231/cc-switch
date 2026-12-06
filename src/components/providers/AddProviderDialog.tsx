import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { FullScreenPanel } from "@/components/common/FullScreenPanel";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  PresetStepContext,
  type PresetStepState,
} from "@/components/providers/forms/presetStep";
import type { Provider, CustomEndpoint, UniversalProvider } from "@/types";
import type { AppId } from "@/lib/api";
import { providersApi, universalProvidersApi } from "@/lib/api";
import type {
  EditorConflictPolicy,
  ProviderEditorSave,
} from "@/lib/api/providers";
import { useLiveEditConflict } from "@/components/providers/LiveEditConflictDialog";
import { toastEditorViewFailed } from "@/components/providers/forms/hooks/useDraftEditorProjection";
import {
  ProviderForm,
  type ProviderFormValues,
} from "@/components/providers/forms/ProviderForm";
import { AuthSettingsPanel } from "@/components/providers/AuthSettingsPanel";
import { ExistingProviderPickerDialog } from "@/components/providers/ExistingProviderPickerDialog";
import { UniversalProviderFormModal } from "@/components/universal/UniversalProviderFormModal";
import { UniversalProviderPanel } from "@/components/universal";
import { providerPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { geminiProviderPresets } from "@/config/geminiProviderPresets";
import { claudeDesktopProviderPresets } from "@/config/claudeDesktopProviderPresets";
import { extractCodexBaseUrl } from "@/utils/codexConfigUtils";
import { extractGrokBuildBaseUrl } from "@/utils/grokBuildConfig";
import { GROKBUILD_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";
import type { OpenClawSuggestedDefaults } from "@/config/openclawProviderPresets";
import type { UniversalProviderPreset } from "@/config/universalProviderPresets";
import type { AuthCenterTarget } from "@/lib/api";
import type { AppMode } from "@/types/proxy";
import { appHas } from "@/config/appSpecs";
import type { ProviderCopyDraft } from "@/lib/api/providerCopy";

interface AddProviderDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  appId: AppId;
  draft?: ProviderCopyDraft;
  onSubmit: (
    provider: Omit<Provider, "id"> & {
      providerKey?: string;
      suggestedDefaults?: OpenClawSuggestedDefaults;
      ensureClaudeDesktopOfficialSeed?: boolean;
      ensureGrokBuildOfficialSeed?: boolean;
      editorSave?: ProviderEditorSave;
    },
  ) => Promise<void> | void;
  /** 从供应商页哪一格打开的，见 ProviderForm 的同名参数 */
  modeView?: AppMode;
  /** 第 1 步选了「从已有供应商」里的一张卡：由外面带着预填内容重开新增页 */
  onPrefillFromExisting?: (draft: ProviderCopyDraft) => void;
}

export function AddProviderDialog({
  open,
  onOpenChange,
  appId,
  draft,
  onSubmit,
  modeView,
  onPrefillFromExisting,
}: AddProviderDialogProps) {
  const { t } = useTranslation();
  // OpenCode and OpenClaw don't support universal providers
  const showUniversalTab =
    appId !== "opencode" &&
    appId !== "openclaw" &&
    appId !== "hermes" &&
    appId !== "pi" &&
    appId !== "omp" &&
    appId !== "mcode" &&
    appId !== "dsh" &&
    appId !== "kimi" &&
    appId !== "qoder" &&
    appId !== "copilot" &&
    appId !== "workbuddy" &&
    appId !== "codebuddy" &&
    appId !== "zcode" &&
    appId !== "grokbuild" &&
    appId !== "claude-desktop";
  // 两步：先选预设，再填写（每次打开都从第 1 步开始）
  const [step, setStep] = useState<"pick" | "form">(draft ? "form" : "pick");
  const initialData = useMemo(
    () =>
      draft ? { ...draft.provider, providerKey: draft.provider.id } : undefined,
    [draft],
  );
  const [pickerHost, setPickerHost] = useState<HTMLDivElement | null>(null);
  const [manageUniversalOpen, setManageUniversalOpen] = useState(false);
  useEffect(() => {
    if (open) setStep(draft ? "form" : "pick");
  }, [open, appId, draft]);
  const selectorCount = useRef(0);
  const registerSelector = useCallback(() => {
    selectorCount.current += 1;
    return () => {
      selectorCount.current -= 1;
    };
  }, []);
  const [existingPickerOpen, setExistingPickerOpen] = useState(false);
  const openExistingPicker = useCallback(() => setExistingPickerOpen(true), []);
  const stepState = useMemo<PresetStepState>(
    () => ({
      appId,
      step,
      setStep,
      host: pickerHost,
      registerSelector,
      onPickExisting: onPrefillFromExisting ? openExistingPicker : undefined,
    }),
    [
      appId,
      step,
      pickerHost,
      registerSelector,
      onPrefillFromExisting,
      openExistingPicker,
    ],
  );
  const [universalFormOpen, setUniversalFormOpen] = useState(false);
  const [selectedUniversalPreset, setSelectedUniversalPreset] =
    useState<UniversalProviderPreset | null>(null);
  const formSessionSequence = useRef(0);
  const formSessionToken = useMemo(
    () => ++formSessionSequence.current,
    [appId, open],
  );
  const currentFormSessionToken = useRef(formSessionToken);
  currentFormSessionToken.current = formSessionToken;
  const [formSubmittingState, setFormSubmittingState] = useState({
    token: formSessionToken,
    submitting: false,
  });
  const isFormSubmitting =
    formSubmittingState.token === formSessionToken &&
    formSubmittingState.submitting;
  const handleSubmittingChange = useCallback(
    (submitting: boolean) => {
      if (currentFormSessionToken.current === formSessionToken) {
        setFormSubmittingState({ token: formSessionToken, submitting });
      }
    },
    [formSessionToken],
  );
  // 表单用了聚合的简化布局：页头应用名后标「聚合模式」
  const [stackLayoutState, setStackLayoutState] = useState({
    token: formSessionToken,
    stackLayout: false,
  });
  const stackLayout =
    stackLayoutState.token === formSessionToken && stackLayoutState.stackLayout;
  const handleStackLayoutChange = useCallback(
    (next: boolean) => {
      if (currentFormSessionToken.current === formSessionToken) {
        setStackLayoutState({ token: formSessionToken, stackLayout: next });
      }
    },
    [formSessionToken],
  );
  const [accountLoginState, setAccountLoginState] = useState({
    token: formSessionToken,
    accountLogin: false,
  });
  const accountLogin =
    accountLoginState.token === formSessionToken &&
    accountLoginState.accountLogin;
  const handleAccountLoginChange = useCallback(
    (next: boolean) => {
      if (currentFormSessionToken.current === formSessionToken) {
        setAccountLoginState({ token: formSessionToken, accountLogin: next });
      }
    },
    [formSessionToken],
  );
  const [authSettingsTarget, setAuthSettingsTarget] =
    useState<AuthCenterTarget | null>(null);

  useEffect(() => {
    setAuthSettingsTarget(null);
    setManageUniversalOpen(false);
    setUniversalFormOpen(false);
    setSelectedUniversalPreset(null);
  }, [appId, open]);

  // Claude：预设的关键字段套在当前 live 上显示（去掉当前供应商的关键字段），保存时
  // 其余部分的改动写进 live，这份底也用来三方比较。
  const [claudeLiveBase, setClaudeLiveBase] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [claudeBaseLoaded, setClaudeBaseLoaded] = useState(false);
  // Codex、Gemini CLI、Grok Build：表单把预设投影到当前配置文件上显示，投影结果就是保存时
  // 三方比较的底（投影进行中或失败时为 null，保存只存供应商）。投影成它的草稿一起留着，
  // 后端按草稿分开预设带的字段和从 live 带进来的字段。
  const [draftEditorBaseState, setDraftEditorBaseState] = useState<{
    token: number;
    value: {
      base: Record<string, unknown>;
      draft?: Record<string, unknown>;
    } | null;
  }>({ token: formSessionToken, value: null });
  const draftEditorBase =
    draftEditorBaseState.token === formSessionToken
      ? draftEditorBaseState.value
      : null;
  const handleDraftEditorBase = useCallback(
    (base: Record<string, unknown> | null, draft?: Record<string, unknown>) => {
      if (currentFormSessionToken.current === formSessionToken) {
        setDraftEditorBaseState({
          token: formSessionToken,
          value: base ? { base, draft } : null,
        });
      }
    },
    [formSessionToken],
  );
  // 新增时表单自己把预设投影到配置文件上的应用（Claude Code 在对话框里取底，见上）。
  const projectsDraft =
    !draft && appId !== "claude" && appHas(appId, "editorView");
  const { submitWithConflictRetry, conflictDialog } =
    useLiveEditConflict(formSessionToken);

  useEffect(() => {
    if (!open || appId !== "claude" || draft) {
      setClaudeLiveBase(null);
      setClaudeBaseLoaded(false);
      return;
    }
    let cancelled = false;
    providersApi
      .getEditorView(appId, {})
      .then((view) => {
        if (!cancelled) setClaudeLiveBase(view.settings);
      })
      .catch((error: unknown) => {
        // 读不了 settings.json：退回只显示预设。
        if (!cancelled) {
          setClaudeLiveBase(null);
          toastEditorViewFailed(t, error);
        }
      })
      .finally(() => {
        if (!cancelled) setClaudeBaseLoaded(true);
      });
    return () => {
      cancelled = true;
    };
  }, [open, appId, draft, t]);

  const closeDialog = useCallback(() => {
    setAuthSettingsTarget(null);
    // 表单每次打开都会重新投影；这里清掉，免得下次打开时先用上一次的底。
    setDraftEditorBaseState({ token: formSessionToken, value: null });
    onOpenChange(false);
  }, [onOpenChange, formSessionToken]);

  const handlePanelClose = useCallback(() => {
    if (authSettingsTarget) {
      setAuthSettingsTarget(null);
      return;
    }
    // 第 2 步的返回回到选预设
    if (step === "form" && !draft) {
      setStep("pick");
      return;
    }
    closeDialog();
  }, [authSettingsTarget, closeDialog, step, draft]);
  const [formReadyState, setFormReadyState] = useState({
    token: formSessionToken,
    ready: !appHas(appId, "piFamily"),
  });
  const isFormReady =
    formReadyState.token === formSessionToken
      ? formReadyState.ready
      : !appHas(appId, "piFamily");
  const handleSubmitReadyChange = useCallback(
    (ready: boolean) => {
      if (currentFormSessionToken.current === formSessionToken) {
        setFormReadyState({ token: formSessionToken, ready });
      }
    },
    [formSessionToken],
  );

  const handleUniversalProviderSave = useCallback(
    async (provider: UniversalProvider) => {
      try {
        await universalProvidersApi.upsert(provider);
      } catch (error) {
        console.error(
          "[AddProviderDialog] Failed to save universal provider",
          error,
        );
        toast.error(
          t("universalProvider.addFailed", {
            defaultValue: "统一供应商添加失败",
          }),
        );
        return;
      }

      try {
        await universalProvidersApi.sync(provider.id);
        toast.success(
          t("universalProvider.addedAndSynced", {
            defaultValue: "统一供应商已添加并同步",
          }),
        );
      } catch (error) {
        console.error(
          "[AddProviderDialog] Provider saved but sync failed",
          error,
        );
        toast.warning(
          t("universalProvider.addedButSyncFailed", {
            defaultValue: "统一供应商已添加，但同步失败",
          }),
        );
      }

      if (currentFormSessionToken.current === formSessionToken) {
        setUniversalFormOpen(false);
        setSelectedUniversalPreset(null);
        onOpenChange(false);
      }
    },
    [t, onOpenChange, formSessionToken],
  );

  const handleUniversalFormClose = useCallback(() => {
    setUniversalFormOpen(false);
    setSelectedUniversalPreset(null);
  }, []);

  const handleSubmit = useCallback(
    async (values: ProviderFormValues) => {
      const parsedConfig = JSON.parse(values.settingsConfig) as Record<
        string,
        unknown
      >;

      // 构造基础提交数据
      const providerData: Omit<Provider, "id"> & {
        providerKey?: string;
        suggestedDefaults?: OpenClawSuggestedDefaults;
        ensureClaudeDesktopOfficialSeed?: boolean;
        ensureGrokBuildOfficialSeed?: boolean;
      } = {
        name: values.name.trim(),
        notes: values.notes?.trim() || undefined,
        websiteUrl: values.websiteUrl?.trim() || undefined,
        settingsConfig: parsedConfig,
        icon: values.icon?.trim() || undefined,
        iconColor: values.iconColor?.trim() || undefined,
        ...(values.presetCategory
          ? { category: values.presetCategory }
          : draft?.provider.category
            ? { category: draft.provider.category }
            : {}),
        ...(values.meta ? { meta: values.meta } : {}),
      };
      if (appId === "claude-desktop" && values.presetId) {
        const presetIndex = parseInt(
          values.presetId.replace("claude-desktop-", ""),
        );
        const preset = claudeDesktopProviderPresets[presetIndex];
        providerData.ensureClaudeDesktopOfficialSeed =
          values.presetCategory === "official" &&
          preset?.category === "official";
      }

      if (appId === "grokbuild" && values.presetId) {
        // 绑了 xAI 账号的官方卡是一张新卡（可以有多张）；不绑账号的就是那张固定的
        // 「跟随 Grok CLI 登录」种子卡
        providerData.ensureGrokBuildOfficialSeed =
          values.presetCategory === "official" &&
          values.presetId === GROKBUILD_OFFICIAL_PROVIDER_ID &&
          !values.meta?.authBinding?.accountId;
      }

      // Apps whose native catalog has a stable provider key use it as the
      // managed provider identity.
      if (appHas(appId, "additive") && values.providerKey) {
        providerData.providerKey = values.providerKey;
      }
      const hasCustomEndpoints =
        providerData.meta?.custom_endpoints &&
        Object.keys(providerData.meta.custom_endpoints).length > 0;

      if (!hasCustomEndpoints && values.presetCategory !== "omo") {
        const urlSet = new Set<string>();

        const addUrl = (rawUrl?: string) => {
          const url = (rawUrl || "").trim().replace(/\/+$/, "");
          if (url && url.startsWith("http")) {
            urlSet.add(url);
          }
        };

        if (values.presetId) {
          if (appId === "claude") {
            const presets = providerPresets;
            const presetIndex = parseInt(
              values.presetId.replace("claude-", ""),
            );
            if (
              !isNaN(presetIndex) &&
              presetIndex >= 0 &&
              presetIndex < presets.length
            ) {
              const preset = presets[presetIndex];
              if (preset?.endpointCandidates) {
                preset.endpointCandidates.forEach(addUrl);
              }
            }
          } else if (appId === "codex") {
            const presets = codexProviderPresets;
            const presetIndex = parseInt(values.presetId.replace("codex-", ""));
            if (
              !isNaN(presetIndex) &&
              presetIndex >= 0 &&
              presetIndex < presets.length
            ) {
              const preset = presets[presetIndex];
              if (Array.isArray(preset.endpointCandidates)) {
                preset.endpointCandidates.forEach(addUrl);
              }
            }
          } else if (appId === "gemini" || appId === "agy") {
            const presets = geminiProviderPresets;
            const presetIndex = parseInt(
              values.presetId.replace("gemini-", ""),
            );
            if (
              !isNaN(presetIndex) &&
              presetIndex >= 0 &&
              presetIndex < presets.length
            ) {
              const preset = presets[presetIndex];
              if (Array.isArray(preset.endpointCandidates)) {
                preset.endpointCandidates.forEach(addUrl);
              }
            }
          } else if (appId === "claude-desktop") {
            const presets = claudeDesktopProviderPresets;
            const presetIndex = parseInt(
              values.presetId.replace("claude-desktop-", ""),
            );
            if (
              !isNaN(presetIndex) &&
              presetIndex >= 0 &&
              presetIndex < presets.length
            ) {
              const preset = presets[presetIndex];
              if (Array.isArray(preset.endpointCandidates)) {
                preset.endpointCandidates.forEach(addUrl);
              }
              addUrl(preset.baseUrl);
            }
          }
        }

        if (appId === "claude") {
          const env = parsedConfig.env as Record<string, any> | undefined;
          if (env?.ANTHROPIC_BASE_URL) {
            addUrl(env.ANTHROPIC_BASE_URL);
          }
        } else if (appId === "claude-desktop") {
          const env = parsedConfig.env as Record<string, any> | undefined;
          if (env?.ANTHROPIC_BASE_URL) {
            addUrl(env.ANTHROPIC_BASE_URL);
          }
        } else if (appId === "codex") {
          const config = parsedConfig.config as string | undefined;
          if (config) {
            const extractedBaseUrl = extractCodexBaseUrl(config);
            if (extractedBaseUrl) {
              addUrl(extractedBaseUrl);
            }
          }
        } else if (appId === "gemini" || appId === "agy") {
          const env = parsedConfig.env as Record<string, any> | undefined;
          if (env?.GOOGLE_GEMINI_BASE_URL) {
            addUrl(env.GOOGLE_GEMINI_BASE_URL);
          }
        } else if (appId === "grokbuild") {
          const config = parsedConfig.config as string | undefined;
          if (config) {
            addUrl(extractGrokBuildBaseUrl(config));
          }
        } else if (appId === "opencode") {
          const options = parsedConfig.options as
            | Record<string, any>
            | undefined;
          if (options?.baseURL) {
            addUrl(options.baseURL);
          }
        } else if (appId === "openclaw") {
          // OpenClaw uses baseUrl directly
          if (parsedConfig.baseUrl) {
            addUrl(parsedConfig.baseUrl as string);
          }
        } else if (appId === "hermes") {
          if (parsedConfig.base_url) {
            addUrl(parsedConfig.base_url as string);
          }
        }

        const urls = Array.from(urlSet);
        if (urls.length > 0) {
          const now = Date.now();
          const customEndpoints: Record<string, CustomEndpoint> = {};
          urls.forEach((url) => {
            customEndpoints[url] = {
              url,
              addedAt: now,
              lastUsed: undefined,
            };
          });

          providerData.meta = {
            ...(providerData.meta ?? {}),
            custom_endpoints: customEndpoints,
          };
        }
      }

      // OpenClaw: pass suggestedDefaults for model registration
      if (appId === "openclaw" && values.suggestedDefaults) {
        providerData.suggestedDefaults = values.suggestedDefaults;
      }

      const editorBase =
        appId === "claude"
          ? claudeLiveBase && { base: claudeLiveBase }
          : projectsDraft
            ? draftEditorBase
            : null;
      const submit = async (onConflict: EditorConflictPolicy) => {
        await onSubmit({
          ...providerData,
          ...(editorBase ? { editorSave: { ...editorBase, onConflict } } : {}),
        });
        if (currentFormSessionToken.current === formSessionToken) {
          closeDialog();
        }
      };
      await submitWithConflictRetry(submit);
    },
    [
      appId,
      onSubmit,
      closeDialog,
      claudeLiveBase,
      projectsDraft,
      draftEditorBase,
      submitWithConflictRetry,
      draft,
      formSessionToken,
    ],
  );

  const waitingForClaudeBase =
    !draft && appId === "claude" && !claudeBaseLoaded;

  // 表单已经挂上、却没有预设选择器（没有预设可选的表单）：直接进第 2 步。
  // 子组件的 effect 先于这里执行，选择器在同一次提交里已经登记过了。
  useEffect(() => {
    if (open && !waitingForClaudeBase && selectorCount.current === 0) {
      setStep("form");
    }
  }, [open, waitingForClaudeBase, appId]);

  const footer =
    step === "form" && !accountLogin ? (
      <>
        <Button
          type="button"
          variant="neutral"
          size="regular"
          onClick={closeDialog}
        >
          {t("common.cancel")}
        </Button>
        <Button
          type="submit"
          form="provider-form"
          variant="solid"
          size="regular"
          disabled={isFormSubmitting || !isFormReady}
        >
          {isFormSubmitting && <Loader2 className="h-4 w-4 animate-spin" />}
          {t("common.add")}
        </Button>
      </>
    ) : null;

  const form = (
    <ProviderForm
      key={formSessionToken}
      appId={appId}
      initialData={initialData}
      submitLabel={t("common.add")}
      modeView={modeView}
      onStackLayoutChange={handleStackLayoutChange}
      onSubmit={handleSubmit}
      onCancel={closeDialog}
      onManageAuthAccounts={setAuthSettingsTarget}
      onSubmittingChange={handleSubmittingChange}
      onSubmitReadyChange={handleSubmitReadyChange}
      onAccountLoginChange={handleAccountLoginChange}
      showButtons={false}
      claudeLiveBase={
        appId === "claude" ? (claudeLiveBase ?? undefined) : undefined
      }
      onEditorBaseChange={projectsDraft ? handleDraftEditorBase : undefined}
      onUniversalPresetSelect={
        showUniversalTab
          ? (preset) => {
              setSelectedUniversalPreset(preset);
              setUniversalFormOpen(true);
            }
          : undefined
      }
      onManageUniversalProviders={
        showUniversalTab ? () => setManageUniversalOpen(true) : undefined
      }
    />
  );

  return (
    <FullScreenPanel
      isOpen={open}
      trackUnsavedChanges={step === "form" && !accountLogin}
      title={t("provider.addNewProvider")}
      subtitle={
        stackLayout
          ? t("provider.formSubtitleStack", {
              app: APP_DISPLAY_NAME[appId],
              defaultValue: "{{app}}（聚合模式）",
            })
          : APP_DISPLAY_NAME[appId]
      }
      backLabel={
        step === "form" && !draft
          ? t("providerPreset.backToPick")
          : t("provider.backToList")
      }
      onClose={handlePanelClose}
      footer={footer}
      contentClassName={
        step === "pick"
          ? "flex h-full flex-col space-y-0 p-0"
          : appHas(appId, "piFamily")
            ? "pb-0 pt-4"
            : "pt-4"
      }
    >
      <PresetStepContext.Provider value={stepState}>
        {step === "pick" && (
          <div ref={setPickerHost} className="min-h-0 flex-1" />
        )}
        <div className={step === "pick" ? "hidden" : undefined}>
          {waitingForClaudeBase ? (
            <div className="py-12 text-center text-body text-fg-2">
              {t("common.loading")}
            </div>
          ) : (
            form
          )}
        </div>
      </PresetStepContext.Provider>

      {showUniversalTab && (
        <UniversalProviderFormModal
          isOpen={universalFormOpen}
          onClose={handleUniversalFormClose}
          onSave={handleUniversalProviderSave}
          initialPreset={selectedUniversalPreset}
        />
      )}

      {showUniversalTab && (
        <FullScreenPanel
          isOpen={manageUniversalOpen}
          title={t("universalProvider.manage")}
          onClose={() => setManageUniversalOpen(false)}
        >
          <UniversalProviderPanel />
        </FullScreenPanel>
      )}

      <AuthSettingsPanel
        target={authSettingsTarget}
        onClose={() => setAuthSettingsTarget(null)}
      />
      {existingPickerOpen && onPrefillFromExisting && (
        <ExistingProviderPickerDialog
          app={appId}
          onOpenDraft={(picked) => {
            setExistingPickerOpen(false);
            onPrefillFromExisting(picked);
          }}
          onClose={() => setExistingPickerOpen(false)}
        />
      )}
      {conflictDialog}
    </FullScreenPanel>
  );
}
