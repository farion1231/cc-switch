import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Info, Loader2 } from "lucide-react";
import { toast } from "@/lib/toast";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Notice } from "@/components/ui/notice";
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

interface AddProviderDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  appId: AppId;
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
  /** 点击官方登录预设时统一跳转到授权中心并定位到对应分组 */
  onOpenAuthCenter?: (target: AuthCenterTarget) => void;
  /** 新手教程演示模式：展示真实添加界面但禁用保存、关闭与 live 配置读取 */
  demoMode?: "pick" | "form";
}

export function AddProviderDialog({
  open,
  onOpenChange,
  appId,
  onSubmit,
  modeView,
  onOpenAuthCenter,
  demoMode,
}: AddProviderDialogProps) {
  const { t } = useTranslation();
  // 统一供应商只能同步到这三个应用（`UniversalProviderApps`）
  const showUniversalTab =
    appId === "claude" || appId === "codex" || appId === "gemini";
  // 两步：先选预设，再填写（每次打开都从第 1 步开始）
  const [step, setStep] = useState<"pick" | "form">("pick");
  const [pickerHost, setPickerHost] = useState<HTMLDivElement | null>(null);
  const [manageUniversalOpen, setManageUniversalOpen] = useState(false);
  useEffect(() => {
    if (!open) return;
    setStep(demoMode ?? "pick");
  }, [open, appId, demoMode]);
  const selectorCount = useRef(0);
  const registerSelector = useCallback(() => {
    selectorCount.current += 1;
    return () => {
      selectorCount.current -= 1;
    };
  }, []);
  const [authSettingsTarget, setAuthSettingsTarget] =
    useState<AuthCenterTarget | null>(null);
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
  // Codex、Gemini CLI、Grok Build、Antigravity：表单把预设投影到当前配置文件上显示，投影结果就是保存时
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
  const projectsDraft = appId !== "claude" && appHas(appId, "editorView");
  const { submitWithConflictRetry, conflictDialog } =
    useLiveEditConflict(formSessionToken);

  useEffect(() => {
    if (!open || appId !== "claude") {
      setClaudeLiveBase(null);
      setClaudeBaseLoaded(false);
      return;
    }
    if (demoMode) {
      setClaudeLiveBase({});
      setClaudeBaseLoaded(true);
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
  }, [open, appId, demoMode, t]);

  const closeDialog = useCallback(() => {
    if (demoMode) return;
    setAuthSettingsTarget(null);
    // 表单每次打开都会重新投影；这里清掉，免得下次打开时先用上一次的底。
    setDraftEditorBaseState({ token: formSessionToken, value: null });
    onOpenChange(false);
  }, [demoMode, onOpenChange, formSessionToken]);

  const handleOpenAuthCenter = useCallback(
    (target: AuthCenterTarget) => {
      if (demoMode) return;
      if (onOpenAuthCenter) {
        closeDialog();
        onOpenAuthCenter(target);
      } else {
        setAuthSettingsTarget(target);
      }
    },
    [demoMode, onOpenAuthCenter, closeDialog],
  );

  const stepState = useMemo<PresetStepState>(
    () => ({
      appId,
      step,
      setStep,
      host: pickerHost,
      registerSelector,
      openAuthCenter: demoMode ? undefined : handleOpenAuthCenter,
      demoMode,
    }),
    [appId, step, pickerHost, registerSelector, demoMode, handleOpenAuthCenter],
  );
  const handlePanelClose = useCallback(() => {
    if (demoMode) return;
    if (authSettingsTarget) {
      setAuthSettingsTarget(null);
      return;
    }
    // 第 2 步的返回回到选预设
    if (step === "form") {
      setStep("pick");
      return;
    }
    closeDialog();
  }, [demoMode, authSettingsTarget, closeDialog, step]);

  const handleUniversalProviderSave = useCallback(
    async (provider: UniversalProvider) => {
      if (demoMode) return;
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
    [demoMode, t, onOpenChange, formSessionToken],
  );

  const handleUniversalFormClose = useCallback(() => {
    setUniversalFormOpen(false);
    setSelectedUniversalPreset(null);
  }, []);

  const handleSubmit = useCallback(
    async (values: ProviderFormValues) => {
      if (demoMode) return;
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
        ...(values.presetCategory ? { category: values.presetCategory } : {}),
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
      demoMode,
      appId,
      onSubmit,
      closeDialog,
      claudeLiveBase,
      projectsDraft,
      draftEditorBase,
      submitWithConflictRetry,
      formSessionToken,
    ],
  );

  const waitingForClaudeBase =
    appId === "claude" && !demoMode && !claudeBaseLoaded;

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
          disabled={Boolean(demoMode) || isFormSubmitting}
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
      submitLabel={t("common.add")}
      modeView={modeView}
      onStackLayoutChange={handleStackLayoutChange}
      onSubmit={handleSubmit}
      onCancel={closeDialog}
      // 表单里的「管理账号」叠在上面打开，别关掉弹窗丢了已填的内容；只有选预设那步才整体跳到授权中心
      onManageAuthAccounts={setAuthSettingsTarget}
      onSubmittingChange={handleSubmittingChange}
      onAccountLoginChange={handleAccountLoginChange}
      showButtons={false}
      claudeLiveBase={
        appId === "claude" && !demoMode
          ? (claudeLiveBase ?? undefined)
          : undefined
      }
      onEditorBaseChange={
        projectsDraft && !demoMode ? handleDraftEditorBase : undefined
      }
      onUniversalPresetSelect={
        showUniversalTab
          ? (preset) => {
              if (demoMode) return;
              setSelectedUniversalPreset(preset);
              setUniversalFormOpen(true);
            }
          : undefined
      }
      onManageUniversalProviders={
        showUniversalTab
          ? () => {
              if (demoMode) return;
              setManageUniversalOpen(true);
            }
          : undefined
      }
    />
  );

  return (
    <FullScreenPanel
      isOpen={open}
      trackUnsavedChanges={!demoMode && step === "form" && !accountLogin}
      title={t("provider.addNewProvider")}
      subtitle={
        stackLayout
          ? t("provider.formSubtitleStack", {
              app: APP_DISPLAY_NAME[appId],
              defaultValue: "{{app}}（聚合模式）",
            })
          : APP_DISPLAY_NAME[appId]
      }
      actions={
        demoMode ? (
          <Badge variant="secondary">{t("tutorial.demo.badge")}</Badge>
        ) : undefined
      }
      backLabel={
        step === "form"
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
          <div
            ref={setPickerHost}
            data-tour="demo-add-picker"
            className="min-h-0 flex-1"
          />
        )}
        <div
          className={step === "pick" ? "hidden" : undefined}
          data-tour={step === "form" ? "demo-add-form" : undefined}
        >
          {demoMode === "form" && (
            <Notice
              tone="direct"
              icon={Info}
              title={t("tutorial.demo.panelNoticeTitle")}
              className="mb-4"
            >
              {t("tutorial.demo.panelNoticeBody")}
            </Notice>
          )}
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
      {conflictDialog}
    </FullScreenPanel>
  );
}
