import { useEffect, useMemo, useRef, useState } from "react";
import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { settingsApi } from "@/lib/api";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormLabel,
  FormMessage,
} from "@/components/ui/form";
import { Input } from "@/components/ui/input";
import JsonEditor from "@/components/JsonEditor";
import { useDarkMode } from "@/hooks/useDarkMode";
import { providerSchema, type ProviderFormData } from "@/lib/schemas/provider";
import {
  buildLocalProxyRequestOverrides,
  formatRequestOverrideObject,
} from "@/lib/requestOverrides";
import type {
  ClaudeApiKeyField,
  CodexApiFormat,
  CodexChatReasoning,
  GrokDesktopByokConfig,
  PromptCacheRoutingMode,
  ProviderCategory,
  ProviderMeta,
} from "@/types";
import type { ProviderFormProps, ProviderFormValues } from "./ProviderForm";
import { BasicFormFields } from "./BasicFormFields";
import { CodexFormFields } from "./CodexFormFields";
import { isValidBillingMultiplier } from "./BillingMultiplierField";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { InactiveFieldsPanel } from "./InactiveFieldsPanel";
import {
  grokBuildOfficialPreset,
  grokBuildProviderPresets,
  type GrokBuildProviderPreset,
} from "@/config/grokBuildProviderPresets";
import {
  codexApiFormatFromWireApi,
  extractCodexBaseUrl,
  extractCodexModelName,
  extractCodexWireApi,
} from "@/utils/codexConfigUtils";
import {
  buildGrokBuildConfig,
  GROK_BUILD_DEFAULT_API_BACKEND,
  parseGrokBuildConfig,
  updateGrokBuildConfig,
  validateGrokBuildConfig,
} from "@/utils/grokBuildConfig";
import { resolveProviderIcon } from "@/utils/providerIcon";
import { useDraftEditorProjection } from "./hooks/useDraftEditorProjection";
import { GROKBUILD_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";
import { resolveManagedAccountId } from "@/lib/authBinding";
import {
  GrokAccountSelect,
  GrokDesktopAccountSelect,
} from "./GrokOfficialAccount";
import {
  EMPTY_GROK_DESKTOP_BYOK,
  GrokDesktopByokSection,
  parseCustomModelsList,
} from "./GrokDesktopByokSection";

function urlHost(raw: string): string {
  const trimmed = raw.trim();
  const afterScheme = trimmed.includes("://")
    ? (trimmed.split("://")[1] ?? "")
    : trimmed;
  const authority = afterScheme.split(/[/?#]/)[0] ?? "";
  return authority.split(":")[0]?.toLowerCase() ?? "";
}

type GrokBuildProviderFormProps = Omit<ProviderFormProps, "appId">;

// 预设列表见 grokBuildProviderPresets.ts：独立维护（与 Codex 预设无联动），
// 不含官方 / OAuth / 国产官方直连 / 纯开源托管站，默认模型为 Grok 系。
const grokPresetEntries: Array<{
  id: string;
  preset: GrokBuildProviderPreset;
}> = [
  { id: GROKBUILD_OFFICIAL_PROVIDER_ID, preset: grokBuildOfficialPreset },
  ...grokBuildProviderPresets.map((preset, index) => ({
    id: `grokbuild-${index}`,
    preset,
  })),
];

export function GrokBuildProviderForm({
  providerId,
  submitLabel,
  onSubmit,
  onCancel,
  onSubmittingChange,
  initialData,
  showButtons = true,
  inactiveFields = [],
  onEditorBaseChange,
  onManageAuthAccounts,
}: GrokBuildProviderFormProps) {
  const { t } = useTranslation();
  const isDarkMode = useDarkMode();
  const initialConfigText =
    typeof initialData?.settingsConfig?.config === "string"
      ? initialData.settingsConfig.config
      : undefined;
  const initialConfig = useMemo(
    () => parseGrokBuildConfig(initialConfigText, initialData?.name),
    [initialConfigText, initialData?.name],
  );

  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(
    initialData ? null : "custom",
  );
  const [category, setCategory] = useState<ProviderCategory | undefined>(
    initialData?.category ?? "custom",
  );
  // 官方卡绑定的授权中心 xAI 账号（null = 跟随 Grok CLI 登录）
  const [selectedXaiAccountId, setSelectedXaiAccountId] = useState<
    string | null
  >(() => resolveManagedAccountId(initialData?.meta, "xai_oauth"));
  // 官方卡可选联动的 Grok Build Desktop 账号（null = 不联动桌面端）
  const [selectedDesktopAccountId, setSelectedDesktopAccountId] = useState<
    string | null
  >(() => initialData?.meta?.grokDesktopAccountId ?? null);
  const [desktopByokSync, setDesktopByokSync] = useState<boolean>(
    () => initialData?.meta?.grokDesktopByokSync ?? false,
  );
  const desktopByokTouchedRef = useRef(false);
  const isTauriRuntime =
    typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
  const { data: desktopStatus } = useQuery({
    queryKey: ["grokbuild-desktop-status"],
    queryFn: () => settingsApi.getGrokBuildDesktopStatus(),
    enabled: !initialData && isTauriRuntime,
    staleTime: 30_000,
  });

  useEffect(() => {
    if (
      !initialData &&
      !desktopByokTouchedRef.current &&
      category !== "official" &&
      (desktopStatus?.installed || desktopStatus?.dataDirExists)
    ) {
      setDesktopByokSync(true);
    }
  }, [
    category,
    desktopStatus?.dataDirExists,
    desktopStatus?.installed,
    initialData,
  ]);
  const [useExplicitDesktopByok, setUseExplicitDesktopByok] = useState<boolean>(
    () => Boolean(initialData?.meta?.grokDesktopByok),
  );
  const [desktopByok, setDesktopByok] = useState<GrokDesktopByokConfig>(
    () => initialData?.meta?.grokDesktopByok ?? EMPTY_GROK_DESKTOP_BYOK,
  );
  const [desktopByokModelsText, setDesktopByokModelsText] = useState<string>(
    () => (initialData?.meta?.grokDesktopByok?.customModels ?? []).join(", "),
  );
  const [isPartner, setIsPartner] = useState(
    initialData?.meta?.isPartner ?? false,
  );
  const [partnerPromotionKey, setPartnerPromotionKey] = useState<string>();
  const [profile, setProfile] = useState(initialConfig.model);
  const [upstreamModel, setUpstreamModel] = useState(
    initialConfig.upstreamModel ?? initialConfig.model,
  );
  const [baseUrl, setBaseUrl] = useState(initialConfig.baseUrl);
  const [apiKey, setApiKey] = useState(initialConfig.apiKey);
  const [contextWindow, setContextWindow] = useState(
    String(initialConfig.contextWindow),
  );
  const [rawConfig, setRawConfig] = useState(
    initialConfigText ?? buildGrokBuildConfig(initialConfig),
  );

  // 新增：预设或模板投影到当前 config.toml 上显示。每次重置显示内容都要重新投影（或作废
  // 投影），否则保存时三方比较的底和显示内容对不上。
  const { projectDraft, clearDraftProjection } = useDraftEditorProjection(
    "grokbuild",
    onEditorBaseChange,
  );
  const projectGrokDraft = (config: string, presetCategory?: string) =>
    projectDraft({ config }, presetCategory, (shown) =>
      setRawConfig(typeof shown.config === "string" ? shown.config : config),
    );
  useEffect(() => {
    if (!initialData) projectGrokDraft(rawConfig);
    // 只在打开时投影一次：之后的投影跟着预设切换走。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const [apiFormat, setApiFormat] = useState<CodexApiFormat>(
    (initialData?.meta?.apiFormat as CodexApiFormat | undefined) ??
      "openai_responses",
  );
  const [anthropicAuthField, setAnthropicAuthField] =
    useState<ClaudeApiKeyField>(
      initialData?.meta?.apiKeyField ?? "ANTHROPIC_AUTH_TOKEN",
    );
  const [impersonateClaudeCode, setImpersonateClaudeCode] = useState(
    initialData?.meta?.impersonateClaudeCode === true,
  );
  const [maxOutputTokens, setMaxOutputTokens] = useState(
    initialData?.meta?.maxOutputTokens
      ? String(initialData.meta.maxOutputTokens)
      : "",
  );
  const [codexChatReasoning, setCodexChatReasoning] =
    useState<CodexChatReasoning>(initialData?.meta?.codexChatReasoning ?? {});
  const [promptCacheRouting, setPromptCacheRouting] =
    useState<PromptCacheRoutingMode>(
      initialData?.meta?.promptCacheRouting ?? "auto",
    );
  const [isFullUrl, setIsFullUrl] = useState(
    initialData?.meta?.isFullUrl ?? false,
  );
  const [customUserAgent, setCustomUserAgent] = useState(
    initialData?.meta?.customUserAgent ?? "",
  );
  const [billingMultiplier, setBillingMultiplier] = useState(
    initialData?.meta?.billingMultiplier ?? "",
  );
  const [headersOverride, setHeadersOverride] = useState(
    formatRequestOverrideObject(
      initialData?.meta?.localProxyRequestOverrides?.headers,
    ),
  );
  const [bodyOverride, setBodyOverride] = useState(
    formatRequestOverrideObject(
      initialData?.meta?.localProxyRequestOverrides?.body,
    ),
  );
  const [endpointAutoSelect, setEndpointAutoSelect] = useState(
    initialData?.meta?.endpointAutoSelect ?? true,
  );
  const [isEndpointModalOpen, setIsEndpointModalOpen] = useState(false);
  const [presetEndpoints, setPresetEndpoints] = useState<string[]>([]);
  const [draftCustomEndpoints, setDraftCustomEndpoints] = useState<string[]>(
    [],
  );

  const form = useForm<ProviderFormData>({
    resolver: zodResolver(providerSchema),
    defaultValues: {
      name: initialData?.name ?? initialConfig.name,
      websiteUrl: initialData?.websiteUrl ?? "",
      notes: initialData?.notes ?? "",
      settingsConfig: JSON.stringify({ config: rawConfig }),
      icon:
        resolveProviderIcon(
          "grokbuild",
          initialData?.icon,
          initialData?.iconColor,
        ) ?? "",
      iconColor: initialData?.iconColor ?? "",
    },
    mode: "onSubmit",
  });
  const { isSubmitting } = form.formState;
  const websiteUrl = form.watch("websiteUrl") ?? "";
  // 「获取 API Key」优先用预设的 apiKeyUrl（带推广参数），与 useApiKeyLink 一致
  const apiKeyLinkUrl =
    grokPresetEntries.find((entry) => entry.id === selectedPresetId)?.preset
      .apiKeyUrl || websiteUrl;

  useEffect(() => {
    onSubmittingChange?.(isSubmitting);
  }, [isSubmitting, onSubmittingChange]);

  // Grok Build 预设已不含 cn_official（国产官方直连无法在 Grok CLI 使用）
  const presetCategoryLabels = useMemo(
    () => ({
      official: t("providerForm.categoryOfficial", { defaultValue: "官方" }),
      aggregator: t("providerForm.categoryAggregation", {
        defaultValue: "聚合服务",
      }),
      third_party: t("providerForm.categoryThirdParty", {
        defaultValue: "第三方",
      }),
    }),
    [t],
  );

  const speedTestEndpoints = useMemo(() => {
    const urls = new Set<string>();
    const add = (url?: string) => {
      const normalized = url?.trim().replace(/\/+$/, "");
      if (normalized) urls.add(normalized);
    };
    add(baseUrl);
    presetEndpoints.forEach(add);
    draftCustomEndpoints.forEach(add);
    return Array.from(urls).map((url) => ({ url }));
  }, [baseUrl, draftCustomEndpoints, presetEndpoints]);

  const syncStructuredConfig = (
    overrides: Partial<ReturnType<typeof parseGrokBuildConfig>>,
  ) => {
    const next = {
      model: profile,
      upstreamModel,
      baseUrl,
      name: form.getValues("name") || initialConfig.name,
      apiKey,
      contextWindow: Number.parseInt(contextWindow, 10),
      ...overrides,
      apiBackend: GROK_BUILD_DEFAULT_API_BACKEND,
    };
    setRawConfig((current) => updateGrokBuildConfig(current, next));
  };

  const handlePresetChange = (presetId: string) => {
    setSelectedPresetId(presetId);
    if (presetId === "custom") {
      setCategory("custom");
      setIsPartner(false);
      setPartnerPromotionKey(undefined);
      setPresetEndpoints([]);
      return;
    }

    if (presetId === GROKBUILD_OFFICIAL_PROVIDER_ID) {
      // 官方登录：无 API Key / 地址 / 模型表可填，提交走 ensure seed 流程
      form.setValue("name", grokBuildOfficialPreset.name);
      form.setValue("websiteUrl", grokBuildOfficialPreset.websiteUrl);
      form.setValue("icon", grokBuildOfficialPreset.icon ?? "");
      form.setValue("iconColor", grokBuildOfficialPreset.iconColor ?? "");
      setCategory("official");
      if (!desktopByokTouchedRef.current) {
        setDesktopByokSync(false);
      }
      setIsPartner(false);
      setPartnerPromotionKey(undefined);
      setPresetEndpoints([]);
      setRawConfig("");
      clearDraftProjection();
      return;
    }

    const entry = grokPresetEntries.find(
      (candidate) => candidate.id === presetId,
    );
    if (!entry) return;
    const preset = entry.preset;
    const presetName = preset.nameKey ? String(t(preset.nameKey)) : preset.name;
    const presetBaseUrl = extractCodexBaseUrl(preset.config) ?? "";
    const presetModel = extractCodexModelName(preset.config) ?? profile;
    const presetApiFormat =
      preset.apiFormat ??
      codexApiFormatFromWireApi(extractCodexWireApi(preset.config)) ??
      "openai_responses";
    const presetApiKey =
      "auth" in preset && typeof preset.auth?.OPENAI_API_KEY === "string"
        ? preset.auth.OPENAI_API_KEY
        : "";
    form.setValue("name", presetName);
    form.setValue("websiteUrl", preset.websiteUrl ?? "");
    form.setValue("icon", preset.icon ?? "");
    form.setValue("iconColor", preset.iconColor ?? "");
    setCategory(preset.category ?? "custom");
    setIsPartner(preset.isPartner ?? false);
    setPartnerPromotionKey(preset.partnerPromotionKey);
    setBaseUrl(presetBaseUrl);
    setApiKey(presetApiKey);
    setUpstreamModel(presetModel);
    setApiFormat(presetApiFormat);
    setPresetEndpoints(preset.endpointCandidates ?? []);
    const presetConfig = buildGrokBuildConfig({
      model: profile,
      upstreamModel: presetModel,
      baseUrl: presetBaseUrl,
      name: presetName,
      apiKey: presetApiKey,
      apiBackend: GROK_BUILD_DEFAULT_API_BACKEND,
      contextWindow: Number.parseInt(contextWindow, 10),
    });
    setRawConfig(presetConfig);
    projectGrokDraft(presetConfig, preset.category);
  };

  const handleRawConfigChange = (value: string) => {
    setRawConfig(value);
    if (validateGrokBuildConfig(value)) return;
    const parsed = parseGrokBuildConfig(value, form.getValues("name"));
    setProfile(parsed.model);
    setUpstreamModel(parsed.upstreamModel ?? parsed.model);
    setBaseUrl(parsed.baseUrl);
    setApiKey(parsed.apiKey);
    setContextWindow(String(parsed.contextWindow));
    if (parsed.name) form.setValue("name", parsed.name);
  };

  const handleSubmit = async (values: ProviderFormData) => {
    const name = values.name.trim();

    // 官方条目：config 快照原样透传（新增时为空），不做自定义模型字段校验，
    // 也不重建 config —— 新增走 ensure seed，编辑只允许改名称/图标等元信息。
    if (category === "official") {
      // 绑了账号的卡：切过来时 Grok CLI 的登录换成这个号；不绑就跟随 Grok CLI 自己的登录
      const baseMeta: ProviderMeta = {
        ...(initialData?.meta ?? {}),
        ...(selectedXaiAccountId
          ? {
              authBinding: {
                source: "managed_account" as const,
                authProvider: "xai_oauth" as const,
                accountId: selectedXaiAccountId,
              },
            }
          : { authBinding: undefined }),
        grokDesktopAccountId: selectedDesktopAccountId ?? undefined,
        grokDesktopByokSync: desktopByokSync ? true : undefined,
        grokDesktopByok: undefined,
      };
      const hasMetaValues = Object.values(baseMeta).some(
        (v) => v !== undefined,
      );
      const officialMeta: ProviderMeta | undefined = hasMetaValues
        ? baseMeta
        : undefined;
      await onSubmit({
        ...values,
        name,
        websiteUrl: values.websiteUrl?.trim() ?? "",
        notes: values.notes?.trim() ?? "",
        settingsConfig: JSON.stringify({ config: rawConfig }),
        presetId: selectedPresetId ?? undefined,
        presetCategory: "official",
        isPartner: false,
        meta: officialMeta,
      });
      return;
    }

    const parsedContextWindow = Number.parseInt(contextWindow, 10);
    const envKey = parseGrokBuildConfig(rawConfig).envKey?.trim();
    if (
      !name ||
      !baseUrl.trim() ||
      (!apiKey.trim() && !envKey) ||
      !profile.trim()
    ) {
      toast.error(
        t("providerForm.requiredFields", {
          defaultValue: "请填写供应商名称、API 地址、API Key 和模型",
        }),
      );
      return;
    }
    if (!Number.isInteger(parsedContextWindow) || parsedContextWindow <= 0) {
      toast.error(
        t("grokBuild.contextWindowInvalid", {
          defaultValue: "上下文窗口必须是正整数",
        }),
      );
      return;
    }

    const finalConfig = updateGrokBuildConfig(rawConfig, {
      model: profile,
      upstreamModel,
      baseUrl,
      name,
      apiKey,
      apiBackend: GROK_BUILD_DEFAULT_API_BACKEND,
      contextWindow: parsedContextWindow,
    });
    const configError = validateGrokBuildConfig(finalConfig);
    if (configError) {
      toast.error(
        t("grokBuild.invalidToml", {
          error: configError,
          defaultValue: `config.toml 格式错误: ${configError}`,
        }),
      );
      return;
    }

    const requestOverrides = buildLocalProxyRequestOverrides(
      headersOverride,
      bodyOverride,
    );
    if (requestOverrides.error) {
      toast.error(requestOverrides.error);
      return;
    }
    if (!isValidBillingMultiplier(billingMultiplier)) {
      toast.error(
        t("providerForm.billingMultiplierInvalid", {
          defaultValue: "请输入 0 到 1000 的数字，或留空使用 1 倍。",
        }),
      );
      return;
    }

    const customEndpoints = Object.fromEntries(
      draftCustomEndpoints.map((url) => [
        url,
        { url, addedAt: Date.now(), lastUsed: undefined },
      ]),
    );
    const parsedMaxOutputTokens = Number.parseInt(maxOutputTokens, 10);
    const initialMeta = { ...(initialData?.meta ?? {}) };
    delete initialMeta.custom_endpoints;
    const meta: ProviderMeta = {
      ...initialMeta,
      apiFormat,
      apiKeyField: anthropicAuthField,
      isFullUrl,
      endpointAutoSelect,
      isPartner,
      partnerPromotionKey,
      impersonateClaudeCode,
      promptCacheRouting,
      codexChatReasoning,
      customUserAgent: customUserAgent.trim() || undefined,
      billingMultiplier: billingMultiplier.trim() || undefined,
      localProxyRequestOverrides: requestOverrides.overrides,
      maxOutputTokens:
        Number.isInteger(parsedMaxOutputTokens) && parsedMaxOutputTokens > 0
          ? parsedMaxOutputTokens
          : undefined,
      grokDesktopByokSync: desktopByokSync ? true : undefined,
      grokDesktopByok:
        desktopByokSync && useExplicitDesktopByok
          ? {
              ...desktopByok,
              openAIBaseUrl: desktopByok.openAIBaseUrl?.trim() || null,
              customModels: parseCustomModelsList(desktopByokModelsText),
            }
          : undefined,
    };
    if (!providerId && Object.keys(customEndpoints).length > 0) {
      meta.custom_endpoints = customEndpoints;
    }
    const payload: ProviderFormValues = {
      ...values,
      name,
      websiteUrl: values.websiteUrl?.trim() ?? "",
      notes: values.notes?.trim() ?? "",
      settingsConfig: JSON.stringify({ config: finalConfig }),
      presetId: selectedPresetId ?? undefined,
      presetCategory: category ?? "custom",
      isPartner,
      meta,
    };

    await onSubmit(payload);
  };

  const rawConfigError = validateGrokBuildConfig(rawConfig);

  const hasEnvKeyOnly = useMemo(() => {
    if (apiKey.trim()) return false;
    return Boolean(parseGrokBuildConfig(rawConfig).envKey?.trim());
  }, [apiKey, rawConfig]);

  const autoMappedDesktopByok = useMemo<GrokDesktopByokConfig | null>(() => {
    if (category === "official") return null;
    const trimmedBaseUrl = baseUrl.trim().replace(/\/+$/, "");
    const trimmedApiKey = apiKey.trim();
    const targetModel = upstreamModel.trim() || profile.trim();
    if (!trimmedBaseUrl || !trimmedApiKey || !targetModel) return null;

    const modelLower = targetModel.toLowerCase();
    const host = urlHost(trimmedBaseUrl);
    if (modelLower.startsWith("claude-") || apiFormat === "anthropic") {
      return {
        ...EMPTY_GROK_DESKTOP_BYOK,
        claudeKey: trimmedApiKey,
        useClaudeKey: true,
        openAIBaseUrl: host === "api.anthropic.com" ? null : trimmedBaseUrl,
        customModels: [targetModel],
      };
    }
    if (
      modelLower.startsWith("gemini-") &&
      modelLower !== "gemini-1.5-preview"
    ) {
      return {
        ...EMPTY_GROK_DESKTOP_BYOK,
        googleKey: trimmedApiKey,
        useGoogleKey: true,
        openAIBaseUrl:
          host === "generativelanguage.googleapis.com" ? null : trimmedBaseUrl,
        customModels: [targetModel],
      };
    }
    return {
      ...EMPTY_GROK_DESKTOP_BYOK,
      openAIKey: trimmedApiKey,
      useOpenAIKey: true,
      openAIBaseUrl: trimmedBaseUrl,
      customModels: [targetModel],
    };
  }, [apiFormat, apiKey, baseUrl, category, profile, upstreamModel]);

  return (
    <Form {...form}>
      <form
        id="provider-form"
        onSubmit={form.handleSubmit(handleSubmit)}
        className="space-y-6"
      >
        {!initialData && (
          <ProviderPresetSelector
            selectedPresetId={selectedPresetId}
            presetEntries={grokPresetEntries}
            presetCategoryLabels={presetCategoryLabels}
            onPresetChange={handlePresetChange}
            category={category}
          />
        )}

        <BasicFormFields form={form} />

        {category === "official" && (
          <div className="space-y-4">
            <GrokAccountSelect
              value={selectedXaiAccountId}
              onChange={(accountId, account) => {
                setSelectedXaiAccountId(accountId);
                // 新增时名字还是预设名：带上账号，几张官方卡一眼能分清
                if (!initialData) {
                  const current = form.getValues("name").trim();
                  const presetName = grokBuildOfficialPreset.name;
                  if (
                    current === presetName ||
                    current.startsWith(`${presetName} (`)
                  ) {
                    form.setValue(
                      "name",
                      account ? `${presetName} (${account.login})` : presetName,
                    );
                  }
                }
              }}
              onManageAccounts={
                onManageAuthAccounts
                  ? () => onManageAuthAccounts("xai_oauth")
                  : undefined
              }
            />
            <GrokDesktopAccountSelect
              value={selectedDesktopAccountId}
              onChange={(accountId, account) => {
                setSelectedDesktopAccountId(accountId);
                if (!initialData && !selectedXaiAccountId) {
                  const current = form.getValues("name").trim();
                  const presetName = grokBuildOfficialPreset.name;
                  if (
                    current === presetName ||
                    current.startsWith(`${presetName} (`)
                  ) {
                    form.setValue(
                      "name",
                      account ? `${presetName} (${account.login})` : presetName,
                    );
                  }
                }
              }}
              onManageAccounts={
                onManageAuthAccounts
                  ? () => onManageAuthAccounts("grokbuild_desktop_account")
                  : undefined
              }
            />
            <GrokDesktopByokSection
              isOfficial
              syncEnabled={desktopByokSync}
              onSyncEnabledChange={(enabled) => {
                desktopByokTouchedRef.current = true;
                setDesktopByokSync(enabled);
              }}
              useExplicit={false}
              onUseExplicitChange={() => {}}
              config={desktopByok}
              onConfigChange={setDesktopByok}
              modelsText={desktopByokModelsText}
              onModelsTextChange={setDesktopByokModelsText}
            />
          </div>
        )}

        {category !== "official" && (
          <>
            <CodexFormFields
              appId="grokbuild"
              providerId={providerId}
              codexApiKey={apiKey}
              onApiKeyChange={(value) => {
                setApiKey(value);
                syncStructuredConfig({ apiKey: value });
              }}
              category={category}
              shouldShowApiKeyLink={Boolean(apiKeyLinkUrl)}
              websiteUrl={apiKeyLinkUrl}
              isPartner={isPartner}
              partnerPromotionKey={partnerPromotionKey}
              shouldShowSpeedTest
              codexBaseUrl={baseUrl}
              onBaseUrlChange={(value) => {
                setBaseUrl(value);
                syncStructuredConfig({ baseUrl: value });
              }}
              isFullUrl={isFullUrl}
              onFullUrlChange={setIsFullUrl}
              isEndpointModalOpen={isEndpointModalOpen}
              onEndpointModalToggle={setIsEndpointModalOpen}
              onCustomEndpointsChange={setDraftCustomEndpoints}
              autoSelect={endpointAutoSelect}
              onAutoSelectChange={setEndpointAutoSelect}
              codexModel={upstreamModel}
              onModelChange={(value) => {
                setUpstreamModel(value);
                syncStructuredConfig({ upstreamModel: value });
              }}
              apiFormat={apiFormat}
              onApiFormatChange={(value) => {
                setApiFormat(value);
              }}
              anthropicAuthField={anthropicAuthField}
              onAnthropicAuthFieldChange={setAnthropicAuthField}
              impersonateClaudeCode={impersonateClaudeCode}
              onImpersonateClaudeCodeChange={setImpersonateClaudeCode}
              maxOutputTokens={maxOutputTokens}
              onMaxOutputTokensChange={setMaxOutputTokens}
              codexChatReasoning={codexChatReasoning}
              onCodexChatReasoningChange={setCodexChatReasoning}
              promptCacheRouting={promptCacheRouting}
              onPromptCacheRoutingChange={setPromptCacheRouting}
              speedTestEndpoints={speedTestEndpoints}
              customUserAgent={customUserAgent}
              billingMultiplier={billingMultiplier}
              onBillingMultiplierChange={setBillingMultiplier}
              onCustomUserAgentChange={setCustomUserAgent}
              localProxyHeadersOverride={headersOverride}
              onLocalProxyHeadersOverrideChange={setHeadersOverride}
              localProxyBodyOverride={bodyOverride}
              onLocalProxyBodyOverrideChange={setBodyOverride}
            />

            <FormItem>
              <FormLabel htmlFor="grokbuild-context-window">
                {t("grokBuild.contextWindow", { defaultValue: "上下文窗口" })}
              </FormLabel>
              <Input
                id="grokbuild-context-window"
                type="number"
                min={1}
                step={1}
                inputMode="numeric"
                value={contextWindow}
                onChange={(event) => {
                  const value = event.target.value;
                  setContextWindow(value);
                  syncStructuredConfig({
                    contextWindow: Number.parseInt(value, 10),
                  });
                }}
              />
            </FormItem>

            <GrokDesktopByokSection
              isOfficial={false}
              syncEnabled={desktopByokSync}
              onSyncEnabledChange={(enabled) => {
                desktopByokTouchedRef.current = true;
                setDesktopByokSync(enabled);
              }}
              useExplicit={useExplicitDesktopByok}
              onUseExplicitChange={setUseExplicitDesktopByok}
              config={desktopByok}
              onConfigChange={setDesktopByok}
              modelsText={desktopByokModelsText}
              onModelsTextChange={setDesktopByokModelsText}
              autoMappedConfig={autoMappedDesktopByok}
              hasEnvKeyOnly={hasEnvKeyOnly}
            />

            <div className="space-y-2">
              <FormLabel htmlFor="grokbuild-config-toml">
                {t("grokBuild.rawConfig", { defaultValue: "config.toml" })}
              </FormLabel>
              <p className="text-xs text-fg-2">
                {t("grokBuild.keyFieldsHint", {
                  defaultValue:
                    "默认模型（models.default）和它指向的模型表随供应商切换；其余是 Grok Build 全局设置，保存后对所有供应商生效。",
                })}
              </p>
              <JsonEditor
                value={rawConfig}
                onChange={handleRawConfigChange}
                placeholder=""
                darkMode={isDarkMode}
                rows={3}
                showValidation={false}
                language="javascript"
              />
              {rawConfigError && (
                <p className="text-xs text-destructive">
                  {t("grokBuild.invalidToml", {
                    error: rawConfigError,
                    defaultValue: `Invalid config.toml: ${rawConfigError}`,
                  })}
                </p>
              )}
              <InactiveFieldsPanel
                fields={inactiveFields}
                hint={t("grokBuild.inactiveFieldsHint", {
                  defaultValue:
                    "这些是旧版存进卡里的设置，现在切换不会写出去。点一下复制 TOML，需要时粘贴到上方。",
                })}
                action={{
                  kind: "copy",
                  copiedText: t("grokBuild.inactiveFieldCopied", {
                    defaultValue: "已复制",
                  }),
                }}
              />
            </div>
          </>
        )}

        <FormField
          control={form.control}
          name="settingsConfig"
          render={() => (
            <FormItem className="hidden">
              <FormControl>
                <Input type="hidden" />
              </FormControl>
              <FormMessage />
            </FormItem>
          )}
        />

        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button variant="outline" type="button" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={isSubmitting}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
