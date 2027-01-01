import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { useTranslation } from "react-i18next";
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
  PromptCacheRoutingMode,
  ProviderCategory,
  ProviderMeta,
} from "@/types";
import type { ProviderFormProps, ProviderFormValues } from "./ProviderForm";
import { BasicFormFields } from "./BasicFormFields";
import {
  CodexFormFields,
  type CodexFormFieldsActions,
} from "./CodexFormFields";
import {
  toUpstreamStreamModeChoice,
  upstreamStreamModeMeta,
  type UpstreamStreamModeChoice,
} from "./UpstreamStreamModeField";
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
  extractGrokBuildApiBackend,
  GROK_BUILD_DEFAULT_API_BACKEND,
  GROK_BUILD_DEFAULT_CONTEXT_WINDOW,
  grokApiFormatFromApiBackend,
  hasDefaultGrokModelTable,
  parseGrokBuildConfig,
  supportsGrokDesktopSync,
  updateGrokBuildConfig,
  validateGrokBuildConfigSyntax,
} from "@/utils/grokBuildConfig";
import { resolveProviderIcon } from "@/utils/providerIcon";
import { positiveInteger } from "@/lib/modelMetadata";
import { settingsApi } from "@/lib/api";
import { proxyApi } from "@/lib/api/proxy";
import { toast } from "@/lib/toast";
import { useDraftEditorProjection } from "./hooks/useDraftEditorProjection";
import { useFormIssues } from "./hooks/useFormIssues";
import {
  NAME_FIELD,
  apiKeyIssues,
  nameIssues,
  routeOptionIssues,
  urlIssues,
  type FormIssue,
} from "./helpers/formIssues";
import { GROKBUILD_OFFICIAL_PROVIDER_ID } from "@/utils/providerCapabilities";
import { resolveManagedAccountId } from "@/lib/authBinding";
import { GrokDesktopAccountSelect } from "./GrokOfficialAccount";
import {
  FieldError,
  OfficialAccountAddForm,
  OfficialAccountManagedInfo,
  TokenLimitInput,
  useOfficialAccountAddStep,
} from "./shared";

type GrokBuildProviderFormProps = Omit<ProviderFormProps, "appId">;

const CONFIG_FIELD = "grokbuild-config-toml";
const BILLING_MULTIPLIER_FIELD = "codex-billing-multiplier";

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
  onAccountLoginChange,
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
  const [desktopSync, setDesktopSync] = useState(
    initialData?.meta?.grokDesktopSync === true,
  );
  const { data: desktopStatus } = useQuery({
    queryKey: ["grokbuild-desktop-status"],
    queryFn: () => settingsApi.getGrokBuildDesktopStatus(),
    staleTime: 30_000,
  });
  // 没装桌面端就不出这个开关；已经打开的留着，好让人关掉
  const showDesktopSync =
    desktopStatus?.installed === true ||
    initialData?.meta?.grokDesktopSync === true;
  const showDesktopAccount =
    desktopStatus?.installed === true ||
    Boolean(initialData?.meta?.grokDesktopAccountId);
  const isOfficialAccountAdd = !initialData && category === "official";
  const { showOfficialAccountAdd } = useOfficialAccountAddStep(
    isOfficialAccountAdd,
    onAccountLoginChange,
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
      // meta 没写格式时以 config 里既有的 api_backend 为准（deeplink 导入会保留它），
      // 否则保存会把 chat_completions / messages 静默改回 responses。
      grokApiFormatFromApiBackend(initialConfig.apiBackend) ??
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
  const [peakPricing, setPeakPricing] = useState(
    initialData?.meta?.peakPricing,
  );
  const [proxyUrl, setProxyUrl] = useState(initialData?.meta?.proxyUrl ?? "");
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
  const [upstreamStreamMode, setUpstreamStreamMode] =
    useState<UpstreamStreamModeChoice>(() =>
      toUpstreamStreamModeChoice(initialData?.meta?.upstreamStreamMode),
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
  const name = form.watch("name");
  const websiteUrl = form.watch("websiteUrl") ?? "";

  const isOfficial = category === "official";
  const desktopSyncSupported = supportsGrokDesktopSync({
    baseUrl,
    model: upstreamModel,
    apiFormat,
    isFullUrl,
  });
  // 语法坏了就没法只改表单管的那几项，重写会丢掉里面的全局设置：先锁住上面的字段，等改好
  const configSyntaxError = validateGrokBuildConfigSyntax(rawConfig);
  const codexFieldsRef = useRef<CodexFormFieldsActions>(null);
  const hasEnvKey = Boolean(parseGrokBuildConfig(rawConfig).envKey?.trim());
  const issues: FormIssue[] = [
    ...(isOfficial || !configSyntaxError ? nameIssues(t, name) : []),
    ...(configSyntaxError
      ? [{ field: CONFIG_FIELD, message: "" }]
      : isOfficial
        ? []
        : [
            ...apiKeyIssues(
              t,
              "codexApiKey",
              Boolean(apiKey.trim()) || hasEnvKey,
            ),
            ...urlIssues(t, "codexBaseUrl", baseUrl),
            ...routeOptionIssues({
              billingMultiplierField: BILLING_MULTIPLIER_FIELD,
              billingMultiplier,
              headersOverride,
              bodyOverride,
              reveal: () => codexFieldsRef.current?.expandAdvanced(),
            }),
          ]),
  ];
  const { errorFor, blockSave } = useFormIssues(issues, selectedPresetId ?? "");
  // 「获取 API Key」优先用预设的 apiKeyUrl（带推广参数），与 useApiKeyLink 一致
  const apiKeyLinkUrl =
    grokPresetEntries.find((entry) => entry.id === selectedPresetId)?.preset
      .apiKeyUrl || websiteUrl;

  useEffect(() => {
    onSubmittingChange?.(isSubmitting);
  }, [isSubmitting, onSubmittingChange]);

  // Grok Build 预设已不含 cn_official（国产官方直连无法在 Grok CLI 使用）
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
    setProxyUrl("");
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

  // 逐字输入时中间态 TOML 经常无效（刚打出 `[`、引号暂时不成对），这时读不到
  // api_backend。记住上一次读到的值，读不到时用它比较，否则恢复有效后
  // responses 会被当成「刚改动」而覆盖 meta 里的真实格式。
  const lastApiBackendRef = useRef<string | undefined>(undefined);

  const handleRawConfigChange = (value: string) => {
    const previousApiBackend =
      extractGrokBuildApiBackend(rawConfig) ?? lastApiBackendRef.current;
    const nextApiBackend = extractGrokBuildApiBackend(value);
    lastApiBackendRef.current = nextApiBackend ?? previousApiBackend;
    setRawConfig(value);
    if (!hasDefaultGrokModelTable(value)) return;
    const parsed = parseGrokBuildConfig(value, form.getValues("name"));
    setProfile(parsed.model);
    setUpstreamModel(parsed.upstreamModel ?? parsed.model);
    setBaseUrl(parsed.baseUrl);
    setApiKey(parsed.apiKey);
    setContextWindow(String(parsed.contextWindow));
    // 只在 api_backend 本身被改动时才同步上游格式：表单保存过的卡
    // api_backend 一律是 responses、真实格式只记在 meta 里，改无关设置
    // 不能把 Chat / Anthropic / Gemini 卡覆盖成 Responses；删掉
    // api_backend 这一行同样不触发（没写不等于改成了 responses）。
    if (nextApiBackend && nextApiBackend !== previousApiBackend) {
      const rawApiFormat = grokApiFormatFromApiBackend(nextApiBackend);
      if (rawApiFormat) setApiFormat(rawApiFormat);
    }
    if (parsed.name) form.setValue("name", parsed.name);
  };

  const handleSubmit = async (values: ProviderFormData) => {
    if (blockSave()) return;
    const name = values.name.trim();

    // 官方条目：config 快照原样透传（新增时为空），不做自定义模型字段校验，
    // 也不重建 config —— 新增走 ensure seed，编辑只允许改名称/图标等元信息和
    // 全局设置（config.toml 编辑器，保存时后端三方比较写 live、行保持快照）。
    if (isOfficial) {
      // 绑了账号的卡：切过来时 Grok CLI 的登录换成这个号；不绑就跟随 Grok CLI 自己的登录
      const boundMeta: ProviderMeta | undefined = selectedXaiAccountId
        ? {
            ...(initialData?.meta ?? {}),
            authBinding: {
              source: "managed_account",
              authProvider: "xai_oauth",
              accountId: selectedXaiAccountId,
            },
          }
        : initialData?.meta?.authBinding
          ? { ...initialData.meta, authBinding: undefined }
          : initialData?.meta;
      const officialMeta: ProviderMeta | undefined =
        selectedDesktopAccountId || boundMeta?.grokDesktopAccountId
          ? {
              ...boundMeta,
              grokDesktopAccountId: selectedDesktopAccountId ?? undefined,
            }
          : boundMeta;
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

    // 留空沿用 Grok Build 的默认窗口，和输入框里的提示一致
    const parsedContextWindow =
      positiveInteger(contextWindow) ?? GROK_BUILD_DEFAULT_CONTEXT_WINDOW;
    const finalConfig = updateGrokBuildConfig(rawConfig, {
      model: profile,
      upstreamModel,
      baseUrl,
      name,
      apiKey,
      apiBackend: GROK_BUILD_DEFAULT_API_BACKEND,
      contextWindow: parsedContextWindow,
    });
    const requestOverrides = buildLocalProxyRequestOverrides(
      headersOverride,
      bodyOverride,
    );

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
      peakPricing,
      proxyUrl: proxyUrl.trim() || undefined,
      localProxyRequestOverrides: requestOverrides.overrides,
      upstreamStreamMode: upstreamStreamModeMeta(upstreamStreamMode),
      maxOutputTokens:
        Number.isInteger(parsedMaxOutputTokens) && parsedMaxOutputTokens > 0
          ? parsedMaxOutputTokens
          : undefined,
      grokDesktopSync: desktopSync || undefined,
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

    // 本次保存把 config 里的 chat_completions / messages 改写成了
    // responses（Grok 侧固定写 responses），上游格式靠本地路由转换；
    // 还没接管 Grok Build 时直连请求会直接以 Responses 发给上游，
    // 只支持 Chat 的中转会失败，提醒一句开启本地路由。
    // 结构化字段编辑会先把 rawConfig 里的 api_backend 改写成 responses，
    // 所以打开时的值也要算
    const hadNonResponsesBackend = [
      initialConfig.apiBackend,
      extractGrokBuildApiBackend(rawConfig),
    ].some((backend) => backend && backend !== GROK_BUILD_DEFAULT_API_BACKEND);
    if (apiFormat !== "openai_responses" && hadNonResponsesBackend) {
      try {
        const takeover = await proxyApi.getProxyTakeoverStatus();
        if (!takeover.grokbuild) {
          toast.warning(
            t("grokBuild.routingRequiredAfterSave", {
              defaultValue:
                "已保存：这张卡的上游格式需要本地路由转换，直连时 Grok 会以 Responses 请求上游。请开启本地路由后再使用。",
            }),
          );
        }
      } catch {
        // 查不到接管状态就不提醒，保存本身已经成功
      }
    }
  };

  const presetSelector = !initialData && (
    <ProviderPresetSelector
      selectedPresetId={selectedPresetId}
      presetEntries={grokPresetEntries}
      onPresetChange={handlePresetChange}
    />
  );

  if (isOfficialAccountAdd) {
    return (
      <OfficialAccountAddForm
        form={form}
        presetSelector={presetSelector}
        showPanel={showOfficialAccountAdd}
        authProvider="xai_oauth"
        onManageAuthAccounts={onManageAuthAccounts}
      />
    );
  }

  return (
    <Form {...form}>
      <form
        id="provider-form"
        // 网址格式不对时 zod 先拦下，其余没填的也要一起标出来
        onSubmit={form.handleSubmit(handleSubmit, blockSave)}
        className="space-y-6"
      >
        {presetSelector}

        <fieldset
          disabled={!isOfficial && Boolean(configSyntaxError)}
          className="min-w-0 space-y-6 border-0 p-0 disabled:opacity-50"
        >
          <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />

          {isOfficial && (
            <OfficialAccountManagedInfo
              authProvider="xai_oauth"
              accountId={selectedXaiAccountId}
              onManageAuthAccounts={onManageAuthAccounts}
              onBind={
                initialData &&
                !resolveManagedAccountId(initialData.meta, "xai_oauth")
                  ? setSelectedXaiAccountId
                  : undefined
              }
            />
          )}

          {isOfficial && showDesktopAccount && (
            <GrokDesktopAccountSelect
              value={selectedDesktopAccountId}
              onChange={setSelectedDesktopAccountId}
              onManageAccounts={
                onManageAuthAccounts
                  ? () => onManageAuthAccounts("grokbuild_desktop_account")
                  : undefined
              }
            />
          )}

          {!isOfficial && (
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
                peakPricing={peakPricing}
                onPeakPricingChange={setPeakPricing}
                onCustomUserAgentChange={setCustomUserAgent}
                proxyUrl={proxyUrl}
                onProxyUrlChange={setProxyUrl}
                localProxyHeadersOverride={headersOverride}
                onLocalProxyHeadersOverrideChange={setHeadersOverride}
                localProxyBodyOverride={bodyOverride}
                onLocalProxyBodyOverrideChange={setBodyOverride}
                upstreamStreamMode={upstreamStreamMode}
                onUpstreamStreamModeChange={setUpstreamStreamMode}
                errorFor={errorFor}
                apiKeyRequired={!hasEnvKey}
                actionsRef={codexFieldsRef}
              />

              <FormItem>
                <FormLabel htmlFor="grokbuild-context-window">
                  {t("providerForm.tokenLimits.contextWindow", {
                    defaultValue: "上下文窗口",
                  })}
                </FormLabel>
                <TokenLimitInput
                  kind="context"
                  id="grokbuild-context-window"
                  value={contextWindow}
                  placeholder={String(GROK_BUILD_DEFAULT_CONTEXT_WINDOW)}
                  onChange={(value) => {
                    setContextWindow(value);
                    syncStructuredConfig({
                      contextWindow: Number.parseInt(value, 10),
                    });
                  }}
                />
              </FormItem>

              {showDesktopSync && (
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0 space-y-1">
                    <Label htmlFor="grokbuild-desktop-sync">
                      {t("grokBuild.desktopSync.label", {
                        defaultValue: "同步到 Grok Build Desktop",
                      })}
                    </Label>
                    <p
                      id="grokbuild-desktop-sync-description"
                      className="m-0 text-caption text-fg-2"
                    >
                      {t("grokBuild.desktopSync.description", {
                        defaultValue:
                          "切换到这张卡时，把地址和 API Key 也写进桌面端，重启桌面端后生效。请求连同 Key 会经过 Grok Build 的服务器；你在桌面端里自己加的 Key 可能被替换。Plus 套餐不能用。",
                      })}
                    </p>
                    {!desktopSyncSupported && (
                      <p
                        id="grokbuild-desktop-sync-unsupported"
                        className="m-0 text-caption text-warning-text"
                      >
                        {t("notifications.grokBuildDesktop.unsupportedCard")}
                      </p>
                    )}
                  </div>
                  <Switch
                    id="grokbuild-desktop-sync"
                    aria-describedby={
                      desktopSyncSupported
                        ? "grokbuild-desktop-sync-description"
                        : "grokbuild-desktop-sync-description grokbuild-desktop-sync-unsupported"
                    }
                    checked={desktopSync}
                    // 已经打开的还能关掉
                    disabled={!desktopSyncSupported && !desktopSync}
                    onCheckedChange={setDesktopSync}
                  />
                </div>
              )}
            </>
          )}
        </fieldset>

        {/* 官方条目编辑态同样给 config.toml 入口（与 Codex/Gemini 官方卡一致）：
            显示的是切到官方后的 live 投影，改的是全局设置；新增流程走 ensure
            seed（行内容固定为空快照），没有编辑器可给。 */}
        {(!isOfficial || initialData) && (
          <div className="space-y-2">
            <FormLabel htmlFor={CONFIG_FIELD}>
              {t("grokBuild.rawConfig", { defaultValue: "config.toml" })}
            </FormLabel>
            <p className="text-xs text-fg-2">
              {t("grokBuild.keyFieldsHint", {
                defaultValue:
                  "默认模型和它的模型表随供应商切换；其余是全局设置，保存后对所有供应商生效。",
              })}
            </p>
            <JsonEditor
              id={CONFIG_FIELD}
              value={rawConfig}
              onChange={handleRawConfigChange}
              placeholder=""
              darkMode={isDarkMode}
              rows={3}
              showValidation={false}
              language="javascript"
            />
            <FieldError
              field={CONFIG_FIELD}
              message={
                configSyntaxError
                  ? t("grokBuild.invalidToml", {
                      error: configSyntaxError,
                      defaultValue: `Invalid config.toml: ${configSyntaxError}`,
                    })
                  : undefined
              }
            />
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
