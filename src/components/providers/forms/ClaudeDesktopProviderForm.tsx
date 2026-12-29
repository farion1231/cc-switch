import { useEffect, useMemo, useRef, useState } from "react";
import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  Download,
  Loader2,
  Plus,
  Trash2,
} from "lucide-react";
import { toast } from "@/lib/toast";
import { Button } from "@/components/ui/button";
import { HoverTip } from "@/components/ui/hover-tip";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@/components/ui/collapsible";
import {
  Form,
  FormControl,
  FormField,
  FormItem,
  FormMessage,
} from "@/components/ui/form";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { BasicFormFields, REQUIRED_LABEL } from "./BasicFormFields";
import { CodexOAuthSection } from "./CodexOAuthSection";
import { CopilotAuthSection } from "./CopilotAuthSection";
import { CustomUserAgentField } from "./CustomUserAgentField";
import { BillingMultiplierField } from "./BillingMultiplierField";
import { PeakPricingField } from "./PeakPricingField";
import { LocalProxyRequestOverridesField } from "./LocalProxyRequestOverridesField";
import {
  UpstreamStreamModeField,
  toUpstreamStreamModeChoice,
  upstreamStreamModeMeta,
  type UpstreamStreamModeChoice,
} from "./UpstreamStreamModeField";
import { XaiOAuthSection } from "./XaiOAuthSection";
import { ApiKeySection } from "./shared/ApiKeySection";
import { EndpointField } from "./shared/EndpointField";
import { FieldError, fieldErrorProps } from "./shared/FieldError";
import { FullUrlToggle } from "./shared/FullUrlToggle";
import { ModelDropdown } from "./shared/ModelDropdown";
import { ProviderPresetSelector } from "./ProviderPresetSelector";
import { useApiKeyLink } from "./hooks/useApiKeyLink";
import { providerSchema, type ProviderFormData } from "@/lib/schemas/provider";
import type {
  ClaudeApiFormat,
  ClaudeDesktopModelRoute,
  ProviderCategory,
  ProviderMeta,
} from "@/types";
import type { OpenClawSuggestedDefaults } from "@/config/openclawProviderPresets";
import {
  CLAUDE_DESKTOP_ROLE_ROUTE_IDS,
  claudeDesktopProviderPresets,
  type ClaudeDesktopProviderPreset,
  type ClaudeDesktopRoleId,
} from "@/config/claudeDesktopProviderPresets";
import {
  fetchCodexOauthModels,
  claudeModelFetchApiFormat,
  fetchModelsForConfig,
  fetchXaiOauthModels,
  modelFetchRequestHeaders,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import {
  copilotGetModels,
  copilotGetModelsForAccount,
} from "@/lib/api/copilot";
import { copilotFetchedModels } from "@/lib/copilot-model-options";
import {
  providersApi,
  type ClaudeDesktopDefaultRoute,
} from "@/lib/api/providers";
import { resolveManagedAccountId } from "@/lib/authBinding";
import {
  buildLocalProxyRequestOverrides,
  formatRequestOverrideObject,
} from "@/lib/requestOverrides";
import type { ManagedAuthProvider } from "@/lib/api";
import {
  useCopilotAuth,
  useCodexOauth,
  useFormIssues,
  useXaiOauth,
} from "./hooks";
import {
  NAME_FIELD,
  apiKeyIssues,
  nameIssues,
  routeOptionIssues,
  urlIssues,
  type FormIssue,
} from "./helpers/formIssues";
import { isOAuthProviderType } from "@/config/constants";
import {
  ClaudeReasoningEffortField,
  toClaudeReasoningEffortChoice,
  type ClaudeReasoningEffortChoice,
} from "./ClaudeReasoningEffortField";

export type ClaudeDesktopProviderFormValues = ProviderFormData & {
  presetId?: string;
  presetCategory?: ProviderCategory;
  isPartner?: boolean;
  partnerPromotionKey?: string;
  meta?: ProviderMeta;
  providerKey?: string;
  suggestedDefaults?: OpenClawSuggestedDefaults;
};

type ApiKeyField = "ANTHROPIC_AUTH_TOKEN" | "ANTHROPIC_API_KEY";

type PresetEntry = {
  id: string;
  preset: ClaudeDesktopProviderPreset;
};

export interface ClaudeDesktopProviderFormProps {
  submitLabel: string;
  onSubmit: (values: ClaudeDesktopProviderFormValues) => Promise<void> | void;
  onCancel: () => void;
  onSubmittingChange?: (isSubmitting: boolean) => void;
  initialData?: {
    name?: string;
    websiteUrl?: string;
    notes?: string;
    settingsConfig?: Record<string, unknown>;
    category?: ProviderCategory;
    meta?: ProviderMeta;
    icon?: string;
    iconColor?: string;
  };
  showButtons?: boolean;
  onManageAuthAccounts?: (target: ManagedAuthProvider) => void;
}

type RouteRow = {
  rowId: string;
  route: string;
  model: string;
  labelOverride: string;
  supports1m: boolean;
  /** 取消勾选的档不写进映射，等同没配这一档。 */
  enabled: boolean;
  /** 这个模型允许的最高努力程度（profile 的 `maxEffort`）；空串表示不设上限。 */
  maxEffort: string;
};

/** Claude Desktop 认的努力程度档位，和 `inferenceModels[].maxEffort` 的取值一致。 */
const MAX_EFFORT_OPTIONS = ["low", "medium", "high", "xhigh", "max"] as const;
/** 新加一行时预选的最大强度。 */
const DEFAULT_MAX_EFFORT = "high";
/** Select 不接受空字符串当 value，用这个哨兵表示「不设置上限」。 */
const NO_MAX_EFFORT = "__unset__";

function maxEffortLabelKey(effort: string) {
  switch (effort) {
    case "low":
      return "claudeDesktop.effortLow";
    case "medium":
      return "claudeDesktop.effortMedium";
    case "high":
      return "claudeDesktop.effortHigh";
    case "xhigh":
      return "claudeDesktop.effortXHigh";
    default:
      return "claudeDesktop.effortMax";
  }
}

type RouteRowValues = Omit<RouteRow, "rowId">;

const MODEL_MODE_FIELD = "claude-desktop-model-mode";
const BILLING_MULTIPLIER_FIELD = "claude-desktop-billing-multiplier";
const routeField = (row: RouteRow) => `claude-desktop-route-${row.rowId}`;
const routeEnabledField = (row: RouteRow) =>
  `claude-desktop-route-enabled-${row.rowId}`;
type RouteRole = ClaudeDesktopRoleId;

const CLAUDE_ROUTE_PREFIX = "claude-";
const ANTHROPIC_CLAUDE_ROUTE_PREFIX = "anthropic/claude-";
const LEGACY_ONE_M_MARKER = "[1m]";
const ROLE_ROUTE_IDS = CLAUDE_DESKTOP_ROLE_ROUTE_IDS;
const ROLE_ORDER: RouteRole[] = ["sonnet", "opus", "fable", "haiku"];

function envString(
  settingsConfig: Record<string, unknown> | undefined,
  key: string,
) {
  const env = settingsConfig?.env;
  if (!env || typeof env !== "object") return "";
  const value = (env as Record<string, unknown>)[key];
  return typeof value === "string" ? value : "";
}

function clonePlainRecord(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    return {};
  }
  return { ...(value as Record<string, unknown>) };
}

function routeRoleFromId(route: string): RouteRole {
  const normalized = route.trim().toLowerCase();
  // 与后端 claude_role_keyword 同序（opus → haiku → fable → sonnet）。
  if (normalized.includes("opus")) return "opus";
  if (normalized.includes("haiku")) return "haiku";
  if (normalized.includes("fable")) return "fable";
  return "sonnet";
}

function routeIdForRole(role: RouteRole, usedRoutes: Set<string>) {
  const baseRoute = ROLE_ROUTE_IDS[role];
  if (!usedRoutes.has(baseRoute)) return baseRoute;

  let index = 2;
  while (usedRoutes.has(`${baseRoute}-r${index}`)) {
    index += 1;
  }
  return `${baseRoute}-r${index}`;
}

function fallbackCatalogRouteId(usedRoutes: Set<string>) {
  const role = ROLE_ORDER.find((candidate) => {
    const route = ROLE_ROUTE_IDS[candidate];
    return !usedRoutes.has(route);
  });
  return routeIdForRole(role ?? "sonnet", usedRoutes);
}

function createRouteRow(row: RouteRowValues): RouteRow {
  return {
    rowId: crypto.randomUUID(),
    ...row,
  };
}

function initialRouteRows(
  routes: Record<string, ClaudeDesktopModelRoute> | undefined,
): RouteRow[] {
  const usedRoutes = new Set(
    Object.keys(routes ?? {}).filter((route) => isClaudeSafeRoute(route)),
  );

  return Object.entries(routes ?? {}).map(([route, value]) => {
    const routeId = isClaudeSafeRoute(route)
      ? route
      : fallbackCatalogRouteId(usedRoutes);
    usedRoutes.add(routeId);

    return createRouteRow({
      route: routeId,
      model: value.model ?? "",
      labelOverride:
        value.labelOverride ??
        (!isClaudeSafeRoute(route) ? value.model || route : ""),
      supports1m: value.supports1m ?? false,
      // 没有 enabled 字段的旧配置按启用处理。
      enabled: value.enabled !== false,
      maxEffort: value.maxEffort ?? "",
    });
  });
}

// Proxy 模式对齐 Claude Code：固定 Sonnet / Opus / Fable / Haiku 四档。
// 把任意来源的 route 行按角色归类到固定四槽（缺档留空），保证 UI 永远四行、
// 用户不会漏配某档导致子 agent 找不到模型。
// （fable 自 Desktop 1.12603.1+ 起被 fail-all 校验放行，可作为独立档位。）
function normalizeProxyRows(rows: RouteRow[]): RouteRow[] {
  return ROLE_ORDER.map((role) => {
    const match = rows.find(
      (row) => row.route.trim() && routeRoleFromId(row.route) === role,
    );
    return createRouteRow({
      route: ROLE_ROUTE_IDS[role],
      model: match?.model ?? "",
      labelOverride: match?.labelOverride ?? "",
      supports1m: match?.supports1m ?? false,
      // 没存过这一档就是没启用。不能默认勾上：取消勾选且没填模型的档不会落库，
      // 重新打开时如果按「没有记录 = 启用」会又变回勾选。
      enabled: match?.enabled ?? false,
      maxEffort: match?.maxEffort ?? "",
    });
  });
}

function isClaudeSafeRoute(route: string) {
  const normalized = route.trim().toLowerCase();
  if (normalized.includes(LEGACY_ONE_M_MARKER)) return false;
  const routeTail = normalized.startsWith(ANTHROPIC_CLAUDE_ROUTE_PREFIX)
    ? normalized.slice(ANTHROPIC_CLAUDE_ROUTE_PREFIX.length)
    : normalized.startsWith(CLAUDE_ROUTE_PREFIX)
      ? normalized.slice(CLAUDE_ROUTE_PREFIX.length)
      : "";

  // 角色前缀后必须还有实际模型标识，拒绝 claude-sonnet- 这类退化值
  // （否则会写入 profile 并触发 Claude Desktop fail-all 拒收整组）。
  // 与后端 is_claude_safe_model_id 镜像；fable 自 Desktop 1.12603.1+ 起被校验放行。
  return ["sonnet-", "opus-", "haiku-", "fable-"].some(
    (prefix) =>
      routeTail.startsWith(prefix) && routeTail.length > prefix.length,
  );
}

function defaultRouteRows(
  defaults: ClaudeDesktopDefaultRoute[],
  defaultModel: string,
): RouteRow[] {
  return defaults.map((route, index) =>
    createRouteRow({
      route: route.routeId,
      model: index === 0 ? defaultModel : "",
      labelOverride: "",
      supports1m: route.supports1m,
      enabled: true,
      maxEffort: "",
    }),
  );
}

export function ClaudeDesktopProviderForm({
  submitLabel,
  onSubmit,
  onCancel,
  onSubmittingChange,
  initialData,
  showButtons = true,
  onManageAuthAccounts,
}: ClaudeDesktopProviderFormProps) {
  const { t } = useTranslation();
  const initialMode = isOAuthProviderType(initialData?.meta?.providerType)
    ? "proxy"
    : (initialData?.meta?.claudeDesktopMode ?? "direct");
  const [mode, setMode] = useState<"direct" | "proxy">(initialMode);
  const [apiFormat, setApiFormat] = useState<ClaudeApiFormat>(
    initialData?.meta?.apiFormat ?? "anthropic",
  );
  const [reasoningEffort, setReasoningEffort] =
    useState<ClaudeReasoningEffortChoice>(() =>
      toClaudeReasoningEffortChoice(initialData?.meta?.claudeReasoningEffort),
    );
  const [isFullUrl, setIsFullUrl] = useState(
    initialData?.meta?.isFullUrl ?? false,
  );
  const [baseUrl, setBaseUrl] = useState(
    envString(initialData?.settingsConfig, "ANTHROPIC_BASE_URL"),
  );
  const [apiKey, setApiKey] = useState(
    envString(initialData?.settingsConfig, "ANTHROPIC_AUTH_TOKEN") ||
      envString(initialData?.settingsConfig, "ANTHROPIC_API_KEY"),
  );
  const [apiKeyField, setApiKeyField] = useState<ApiKeyField>(() =>
    envString(initialData?.settingsConfig, "ANTHROPIC_API_KEY")
      ? "ANTHROPIC_API_KEY"
      : "ANTHROPIC_AUTH_TOKEN",
  );
  const [customUserAgent, setCustomUserAgent] = useState(
    initialData?.meta?.customUserAgent ?? "",
  );
  // 路由模式下的请求按它计费（后端 billing_multiplier），和 Claude Code 表单同一字段
  const [billingMultiplier, setBillingMultiplier] = useState(
    initialData?.meta?.billingMultiplier ?? "",
  );
  const [peakPricing, setPeakPricing] = useState(
    initialData?.meta?.peakPricing,
  );
  const [headersOverride, setHeadersOverride] = useState(() =>
    formatRequestOverrideObject(
      initialData?.meta?.localProxyRequestOverrides?.headers,
    ),
  );
  const [bodyOverride, setBodyOverride] = useState(() =>
    formatRequestOverrideObject(
      initialData?.meta?.localProxyRequestOverrides?.body,
    ),
  );
  const [upstreamStreamMode, setUpstreamStreamMode] =
    useState<UpstreamStreamModeChoice>(() =>
      toUpstreamStreamModeChoice(initialData?.meta?.upstreamStreamMode),
    );
  // 已经填过才默认展开
  const [advancedExpanded, setAdvancedExpanded] = useState(
    Boolean(
      customUserAgent ||
        billingMultiplier ||
        peakPricing !== undefined ||
        headersOverride ||
        bodyOverride ||
        upstreamStreamMode !== "auto",
    ),
  );
  const [selectedGitHubAccountId, setSelectedGitHubAccountId] = useState<
    string | null
  >(() => resolveManagedAccountId(initialData?.meta, "github_copilot"));
  const [selectedCodexAccountId, setSelectedCodexAccountId] = useState<
    string | null
  >(() => resolveManagedAccountId(initialData?.meta, "codex_oauth"));
  const [selectedXaiAccountId, setSelectedXaiAccountId] = useState<
    string | null
  >(() => resolveManagedAccountId(initialData?.meta, "xai_oauth"));
  const [codexFastMode, setCodexFastMode] = useState<boolean>(
    () => initialData?.meta?.codexFastMode ?? false,
  );
  const [selectedPresetId, setSelectedPresetId] = useState<string | null>(
    "custom",
  );
  const [activePreset, setActivePreset] = useState<{
    id: string;
    category?: ProviderCategory;
    isPartner?: boolean;
    partnerPromotionKey?: string;
    providerType?: string;
    requiresOAuth?: boolean;
  } | null>(null);
  const [directRoutes, setDirectRoutes] = useState<RouteRow[]>(() => {
    const rows = initialRouteRows(initialData?.meta?.claudeDesktopModelRoutes);
    return initialMode === "direct" ? rows : [];
  });
  const [proxyRoutes, setProxyRoutes] = useState<RouteRow[]>(() => {
    const rows = initialRouteRows(initialData?.meta?.claudeDesktopModelRoutes);
    // proxy 模式归一化成固定四档；但初始无任何 route 时保持空数组，交给 seed
    // effect 用默认路由回填（默认 1M 声明、ANTHROPIC_MODEL 预填），避免过早
    // normalize 成空四档把 routes.length 撑到 4、永久挡住 seed。
    return initialMode === "proxy" && rows.length > 0
      ? normalizeProxyRows(rows)
      : [];
  });
  const didSeedDefaultProxyRoutes = useRef(
    initialMode === "proxy" &&
      Object.keys(initialData?.meta?.claudeDesktopModelRoutes ?? {}).length > 0,
  );

  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetchingModels, setIsFetchingModels] = useState(false);
  const { data: defaultRoutes = [] } = useQuery({
    queryKey: ["claudeDesktopDefaultRoutes"],
    queryFn: () => providersApi.getClaudeDesktopDefaultRoutes(),
  });
  const hasSavedProxyRoutes =
    initialMode === "proxy" &&
    initialData?.meta?.claudeDesktopModelRoutes !== undefined;
  const defaultProxyRouteRows = useMemo(
    () =>
      defaultRouteRows(
        defaultRoutes,
        hasSavedProxyRoutes
          ? ""
          : envString(initialData?.settingsConfig, "ANTHROPIC_MODEL"),
      ),
    [defaultRoutes, hasSavedProxyRoutes, initialData?.settingsConfig],
  );

  const defaultValues: ProviderFormData = useMemo(
    () => ({
      name: initialData?.name ?? "",
      websiteUrl: initialData?.websiteUrl ?? "",
      notes: initialData?.notes ?? "",
      settingsConfig: JSON.stringify(
        initialData?.settingsConfig ?? { env: {} },
        null,
        2,
      ),
      icon: initialData?.icon ?? "",
      iconColor: initialData?.iconColor ?? "",
    }),
    [initialData],
  );

  const form = useForm<ProviderFormData>({
    resolver: zodResolver(providerSchema),
    defaultValues,
    mode: "onSubmit",
  });

  useEffect(() => {
    onSubmittingChange?.(form.formState.isSubmitting || isFetchingModels);
  }, [form.formState.isSubmitting, isFetchingModels, onSubmittingChange]);

  const presetEntries = useMemo<PresetEntry[]>(
    () =>
      // 先编号再过滤 hidden：AddProviderDialog 按 id 里的原数组下标回查预设
      claudeDesktopProviderPresets
        .map((preset, index) => ({
          id: `claude-desktop-${index}`,
          preset,
        }))
        .filter((entry) => !entry.preset.hidden),
    [],
  );

  const activeProviderType =
    activePreset?.providerType ?? initialData?.meta?.providerType;
  // Codex/xAI OAuth ignore editable URLs and use fixed backend endpoints.
  const usesAutomaticCopilotFormat =
    activeProviderType === "github_copilot" ||
    (activeProviderType !== "codex_oauth" &&
      activeProviderType !== "xai_oauth" &&
      baseUrl.includes("githubcopilot.com"));
  // Copilot 卡的模型下拉统一把虚拟模型作为普通选项带上（上游目录不含它）；
  // 某一档或全部档选它都按该请求的有效模型走 /auto，其余档照常走具体模型。
  const dropdownModels: FetchedModel[] = usesAutomaticCopilotFormat
    ? fetchedModels
    : fetchedModels.filter((model) => !model.isCopilotAuto);
  const { isAuthenticated: isCopilotAuthenticated, accounts: copilotAccounts } =
    useCopilotAuth();
  const {
    isAuthenticated: isCodexOauthAuthenticated,
    defaultAccountId: codexOauthDefaultAccountId,
    accounts: codexOauthAccounts,
  } = useCodexOauth();
  const {
    isAuthenticated: isXaiOauthAuthenticated,
    accounts: xaiOauthAccounts,
  } = useXaiOauth();
  const isOfficial =
    initialData?.category === "official" ||
    activePreset?.category === "official";
  const usesManagedOAuth =
    activePreset?.requiresOAuth === true ||
    isOAuthProviderType(activeProviderType);
  const effectiveMode: "direct" | "proxy" = usesManagedOAuth ? "proxy" : mode;
  const needsModelMapping = effectiveMode === "proxy";
  // 直连卡也能当路由、进聚合，所以不看接入方式；Copilot 的转发会跳过 UA 和请求覆盖。
  const supportsRequestOverrides = !isOfficial && !usesAutomaticCopilotFormat;
  const routes = needsModelMapping ? proxyRoutes : directRoutes;
  const setRoutes = needsModelMapping ? setProxyRoutes : setDirectRoutes;

  // Gemini format takes precedence in backend auth detection. Clear it only
  // when saving Copilot, keeping the local selection if the URL changes back.
  const savedApiFormat =
    usesAutomaticCopilotFormat && apiFormat === "gemini_native"
      ? "anthropic"
      : apiFormat;
  const canPassThrough =
    usesAutomaticCopilotFormat ||
    (activeProviderType !== "codex_oauth" &&
      activeProviderType !== "xai_oauth" &&
      savedApiFormat === "anthropic");

  // 直连：填了的行都要是 Claude Desktop 认的模型名，重复的行保存时会合成一条；
  // 模型映射：允许直通的卡可留空或全停用，其余卡至少启用一档。
  const routeIssues = (): FormIssue[] => {
    if (needsModelMapping) {
      if (canPassThrough) {
        return [];
      }
      if (routes.some((route) => route.enabled && route.model.trim())) {
        return [];
      }
      const firstEnabled = routes.find((route) => route.enabled);
      const field = firstEnabled
        ? routeField(firstEnabled)
        : routes[0]
          ? routeEnabledField(routes[0])
          : MODEL_MODE_FIELD;
      return [
        {
          field,
          message: t("claudeDesktop.routesRequired", {
            defaultValue: "至少填写一个模型映射",
          }),
        },
      ];
    }
    const seen = new Set<string>();
    return routes.flatMap((row): FormIssue[] => {
      const route = row.route.trim();
      if (!route && !row.model.trim()) return [];
      const field = routeField(row);
      if (!isClaudeSafeRoute(route))
        return [
          {
            field,
            message: t("claudeDesktop.directModelInvalid", {
              defaultValue:
                "直连模型必须使用 Claude Desktop 可识别的 Sonnet / Opus / Haiku 模型名",
            }),
            live: true,
          },
        ];
      if (seen.has(route))
        return [
          {
            field,
            message: t("providerForm.validation.modelIdDuplicate", {
              model: route,
            }),
            live: true,
          },
        ];
      seen.add(route);
      return [];
    });
  };
  const issues: FormIssue[] = [
    ...nameIssues(t, form.watch("name")),
    ...(isOfficial
      ? []
      : [
          ...(usesManagedOAuth
            ? []
            : apiKeyIssues(t, "apiKey", Boolean(apiKey.trim()))),
          ...urlIssues(t, "baseUrl", baseUrl),
          ...routeIssues(),
          ...(supportsRequestOverrides
            ? routeOptionIssues({
                billingMultiplierField: BILLING_MULTIPLIER_FIELD,
                billingMultiplier,
                headersOverride,
                bodyOverride,
                reveal: () => setAdvancedExpanded(true),
              })
            : []),
        ]),
  ];
  const { errorFor, blockSave } = useFormIssues(issues, selectedPresetId ?? "");

  // API Key 获取/邀请链接（与 Claude Code 表单同款，见 ClaudeFormFields）
  const apiKeyLinkCategory = activePreset?.category ?? initialData?.category;
  const {
    shouldShowApiKeyLink,
    websiteUrl: apiKeyLinkWebsiteUrl,
    isPartner: apiKeyLinkIsPartner,
    partnerPromotionKey: apiKeyLinkPromotionKey,
  } = useApiKeyLink({
    appId: "claude-desktop",
    category: apiKeyLinkCategory,
    selectedPresetId,
    presetEntries,
    formWebsiteUrl: form.watch("websiteUrl") || "",
    formBaseUrl: baseUrl,
  });

  const applyDesktopPreset = (preset: ClaudeDesktopProviderPreset) => {
    form.setValue("name", preset.nameKey ? t(preset.nameKey) : preset.name);
    form.setValue("websiteUrl", preset.websiteUrl);
    form.setValue("notes", "");
    form.setValue("icon", preset.icon ?? "");
    form.setValue("iconColor", preset.iconColor ?? "");

    setBaseUrl(preset.baseUrl);
    setApiKey("");
    setApiKeyField(preset.apiKeyField ?? "ANTHROPIC_AUTH_TOKEN");
    setApiFormat(preset.apiFormat ?? "anthropic");
    setReasoningEffort("auto");
    // 预设不携带完整 URL 标记：切预设时复位，避免上一个供应商的开关状态残留。
    setIsFullUrl(false);

    const presetMode =
      preset.requiresOAuth === true || isOAuthProviderType(preset.providerType)
        ? "proxy"
        : preset.mode;
    setMode(presetMode);
    setDirectRoutes(
      presetMode === "direct" && preset.modelRoutes
        ? preset.modelRoutes.map((route) =>
            createRouteRow({
              route: route.upstreamModel,
              model: "",
              labelOverride: route.labelOverride ?? "",
              supports1m: route.supports1m,
              enabled: true,
              maxEffort: "",
            }),
          )
        : [],
    );
    if (presetMode === "proxy" && preset.modelRoutes) {
      didSeedDefaultProxyRoutes.current = true;
      setProxyRoutes(
        normalizeProxyRows(
          preset.modelRoutes.map((r) =>
            createRouteRow({
              route: r.routeId,
              model: r.upstreamModel,
              labelOverride: r.labelOverride ?? "",
              supports1m: r.supports1m,
              enabled: true,
              maxEffort: "",
            }),
          ),
        ),
      );
    } else {
      didSeedDefaultProxyRoutes.current = false;
      setProxyRoutes([]);
    }
  };

  const handlePresetChange = (value: string) => {
    setSelectedPresetId(value);
    // 预设不带这几项：换预设时清空，避免上一个供应商的请求头留给下一家。
    setCustomUserAgent("");
    setHeadersOverride("");
    setBodyOverride("");

    if (value === "custom") {
      setActivePreset(null);
      form.reset(defaultValues);
      setBaseUrl("");
      setApiKey("");
      setApiKeyField("ANTHROPIC_AUTH_TOKEN");
      setApiFormat("anthropic");
      setReasoningEffort("auto");
      setIsFullUrl(false);
      didSeedDefaultProxyRoutes.current = false;
      setMode("direct");
      setDirectRoutes([]);
      setProxyRoutes([]);
      return;
    }

    const entry = presetEntries.find((item) => item.id === value);
    if (!entry) return;

    setActivePreset({
      id: value,
      category: entry.preset.category,
      isPartner: entry.preset.isPartner,
      partnerPromotionKey: entry.preset.partnerPromotionKey,
      providerType: entry.preset.providerType,
      requiresOAuth: entry.preset.requiresOAuth,
    });
    applyDesktopPreset(entry.preset);
  };

  const updateRoute = (index: number, patch: Partial<RouteRowValues>) => {
    setRoutes((current) =>
      current.map((row, i) => (i === index ? { ...row, ...patch } : row)),
    );
  };

  // 菜单显示名仍等于原来的实际请求模型（保存时自动回落出来的）就跟着模型走，
  // 否则编辑已有映射卡只换模型，Desktop 菜单和 profile 里仍是旧模型名（#9203）。
  // 从下拉选模型时，留空的显示名也一并填上。
  const updateRouteModel = (
    index: number,
    model: string,
    fillEmptyLabel = false,
  ) => {
    setRoutes((current) =>
      current.map((row, i) => {
        if (i !== index) return row;
        const label = row.labelOverride.trim();
        const labelFollowsModel = label
          ? label === row.model.trim()
          : fillEmptyLabel;
        const fillDefaultMaxEffort =
          effectiveMode === "proxy" &&
          !row.model.trim() &&
          Boolean(model.trim()) &&
          !row.maxEffort;
        return {
          ...row,
          model,
          labelOverride: labelFollowsModel ? model : row.labelOverride,
          maxEffort: fillDefaultMaxEffort ? DEFAULT_MAX_EFFORT : row.maxEffort,
        };
      }),
    );
  };

  const handleModelMappingChange = (checked: boolean) => {
    if (usesManagedOAuth) return;
    setMode(checked ? "proxy" : "direct");
    // 完整 URL 只在本地路由下生效；切回直连时清掉标记，避免保存时撞上后端
    // validate_direct_provider 对 full URL 的拒绝（直连模式无法表达完整 URL）。
    if (!checked) {
      setIsFullUrl(false);
    }
    if (checked) {
      // 切到 proxy：只恢复/初始化映射模式自己的固定四档，不复用直连模型列表。
      setProxyRoutes((current) => {
        // 默认路由（默认 1M 声明、ANTHROPIC_MODEL 预填）异步加载完成前，若当前
        // 无路由则保持空数组，交给 seed effect 在加载后回填；不要过早 normalize
        // 成空四档（会把 routes.length 撑到 4、永久挡住 seed）。
        if (current.length === 0 && defaultProxyRouteRows.length === 0) {
          return current;
        }
        const useDefaults =
          current.length === 0 && defaultProxyRouteRows.length > 0;
        if (useDefaults) {
          didSeedDefaultProxyRoutes.current = true;
        }
        return normalizeProxyRows(
          useDefaults ? defaultProxyRouteRows : current,
        );
      });
    }
  };

  useEffect(() => {
    if (
      didSeedDefaultProxyRoutes.current ||
      effectiveMode !== "proxy" ||
      proxyRoutes.length > 0 ||
      defaultProxyRouteRows.length === 0
    ) {
      return;
    }

    didSeedDefaultProxyRoutes.current = true;
    setProxyRoutes(normalizeProxyRows(defaultProxyRouteRows));
  }, [defaultProxyRouteRows, effectiveMode, proxyRoutes.length]);

  // 托管 OAuth 供应商没有地址和 Key，模型列表走各自账号的接口（与 Claude Code 表单一致）。
  // 换账号或换供应商（含切回普通供应商）后旧列表作废，在途请求的结果也丢弃。
  const managedModelsRequestRef = useRef(0);
  useEffect(() => {
    managedModelsRequestRef.current += 1;
    setFetchedModels([]);
    setIsFetchingModels(false);
  }, [
    usesManagedOAuth,
    activeProviderType,
    selectedGitHubAccountId,
    selectedCodexAccountId,
    selectedXaiAccountId,
  ]);

  // 拉到 0 个不算成功，和 Claude Code 表单一样给 info
  const notifyFetchedModelCount = (count: number) => {
    if (count === 0) {
      toast.info(t("providerForm.fetchModelsEmpty"));
      return;
    }
    toast.success(
      t("providerForm.fetchModelsSuccess", {
        count,
        defaultValue: `已获取 ${count} 个模型`,
      }),
    );
  };

  const handleFetchManagedModels = async () => {
    let request: Promise<FetchedModel[]>;
    if (activeProviderType === "github_copilot") {
      if (!isCopilotAuthenticated) {
        toast.error(
          t("copilot.loginRequired", {
            defaultValue: "请先登录 GitHub Copilot",
          }),
        );
        return;
      }
      request = (
        selectedGitHubAccountId
          ? copilotGetModelsForAccount(selectedGitHubAccountId)
          : copilotGetModels()
      ).then((options) =>
        copilotFetchedModels(
          options,
          t("copilot.autoModelName", { defaultValue: "GitHub Copilot Auto" }),
        ),
      );
    } else if (activeProviderType === "codex_oauth") {
      if (!isCodexOauthAuthenticated) {
        toast.error(
          t("codexOauth.loginRequired", {
            defaultValue: "请先登录 ChatGPT 账号",
          }),
        );
        return;
      }
      request = fetchCodexOauthModels(selectedCodexAccountId);
    } else if (activeProviderType === "xai_oauth") {
      if (!isXaiOauthAuthenticated) {
        toast.error(
          t("xaiOauth.loginRequired", {
            defaultValue: "请先登录 xAI 账号",
          }),
        );
        return;
      }
      request = fetchXaiOauthModels(selectedXaiAccountId);
    } else {
      return;
    }

    const requestId = managedModelsRequestRef.current + 1;
    managedModelsRequestRef.current = requestId;
    setIsFetchingModels(true);
    try {
      const models = await request;
      if (managedModelsRequestRef.current !== requestId) return;
      setFetchedModels(models);
      if (models.length === 0 && activeProviderType === "github_copilot") {
        // Copilot Free 账号的模型都不允许在模型选择器中使用，会被后端过滤成空
        toast.info(t("copilot.noPickerModelsClaude"));
        return;
      }
      notifyFetchedModelCount(models.length);
    } catch (error) {
      if (managedModelsRequestRef.current !== requestId) return;
      console.warn("[ClaudeDesktop] Failed to fetch managed models:", error);
      if (activeProviderType === "github_copilot") {
        toast.error(
          t("copilot.loadModelsFailed", {
            defaultValue: "加载 Copilot 模型列表失败",
          }),
        );
      } else {
        showFetchModelsError(error, t);
      }
    } finally {
      if (managedModelsRequestRef.current === requestId) {
        setIsFetchingModels(false);
      }
    }
  };

  const handleFetchModels = async () => {
    if (usesManagedOAuth) {
      await handleFetchManagedModels();
      return;
    }
    if (!baseUrl.trim() || !apiKey.trim()) {
      showFetchModelsError(null, t, {
        hasBaseUrl: Boolean(baseUrl.trim()),
        hasApiKey: Boolean(apiKey.trim()),
      });
      return;
    }

    setIsFetchingModels(true);
    try {
      const models = await fetchModelsForConfig(
        baseUrl.trim(),
        apiKey.trim(),
        // 完整 URL 开关只在路由模式下出现，和保存时写进 meta 的值一致
        needsModelMapping && isFullUrl,
        undefined,
        supportsRequestOverrides ? customUserAgent : undefined,
        {
          apiFormat: claudeModelFetchApiFormat(apiFormat, apiKeyField),
          requestHeaders: supportsRequestOverrides
            ? modelFetchRequestHeaders(headersOverride)
            : undefined,
        },
      );
      setFetchedModels(models);
      notifyFetchedModelCount(models.length);
    } catch (error) {
      showFetchModelsError(error, t, {
        hasBaseUrl: Boolean(baseUrl.trim()),
        hasApiKey: Boolean(apiKey.trim()),
      });
    } finally {
      setIsFetchingModels(false);
    }
  };

  const handleSubmit = async (values: ProviderFormData) => {
    if (blockSave()) return;
    if (isOfficial) {
      // 官方供应商使用 Claude Desktop 内置 1P 模式，保持空 env 占位；
      // 不写 claudeDesktopMode / claudeDesktopModelRoutes / apiFormat，
      // 与启动 seed 的 OFFICIAL_SEEDS 占位语义一致。
      const settingsConfig = clonePlainRecord(initialData?.settingsConfig);
      settingsConfig.env = {};
      const meta: ProviderMeta = { ...(initialData?.meta ?? {}) };
      delete meta.claudeDesktopMode;
      delete meta.claudeDesktopModelRoutes;
      delete meta.apiFormat;
      delete meta.claudeReasoningEffort;
      delete meta.endpointAutoSelect;
      delete meta.isFullUrl;
      await onSubmit({
        ...values,
        name: values.name.trim(),
        websiteUrl: values.websiteUrl?.trim() ?? "",
        notes: values.notes?.trim() ?? "",
        settingsConfig: JSON.stringify(settingsConfig, null, 2),
        meta,
        presetId: activePreset?.id,
        presetCategory: "official",
      });
      return;
    }
    const selectedAccountExists = (
      accountId: string | null,
      accounts: Array<{ id: string }>,
    ) =>
      accountId === null ||
      accounts.some((account) => account.id === accountId);
    const selectedCodexAccountIsUsable = (accountId: string | null) => {
      const effectiveAccountId =
        accountId ??
        codexOauthDefaultAccountId ??
        codexOauthAccounts.find((account) => account.is_default)?.id ??
        codexOauthAccounts[0]?.id;
      return (
        !!effectiveAccountId &&
        codexOauthAccounts.some(
          (account) =>
            account.id === effectiveAccountId && !account.reauth_required,
        )
      );
    };
    const selectedXaiAccountIsUsable = (accountId: string | null) =>
      accountId === null ||
      xaiOauthAccounts.some(
        (account) => account.id === accountId && !account.requires_reauth,
      );
    const managedAuthState =
      activeProviderType === "github_copilot"
        ? {
            authenticated: isCopilotAuthenticated,
            accountId: selectedGitHubAccountId,
            accounts: copilotAccounts,
            loginMessage: t("copilot.loginRequired", {
              defaultValue: "请先登录 GitHub Copilot",
            }),
          }
        : activeProviderType === "codex_oauth"
          ? {
              authenticated: isCodexOauthAuthenticated,
              accountId: selectedCodexAccountId,
              accounts: codexOauthAccounts,
              loginMessage: t("codexOauth.loginRequired", {
                defaultValue: "请先登录 ChatGPT 账号",
              }),
            }
          : activeProviderType === "xai_oauth"
            ? {
                authenticated: isXaiOauthAuthenticated,
                accountId: selectedXaiAccountId,
                accounts: xaiOauthAccounts,
                loginMessage: t("xaiOauth.loginRequired", {
                  defaultValue: "请先登录 xAI 账号",
                }),
              }
            : null;
    if (managedAuthState && !managedAuthState.authenticated) {
      toast.error(managedAuthState.loginMessage);
      return;
    }
    const selectedManagedAccountIsUsable =
      activeProviderType === "codex_oauth"
        ? selectedCodexAccountIsUsable(selectedCodexAccountId)
        : activeProviderType === "xai_oauth"
          ? selectedXaiAccountIsUsable(selectedXaiAccountId)
          : managedAuthState
            ? selectedAccountExists(
                managedAuthState.accountId,
                managedAuthState.accounts,
              )
            : true;
    if (managedAuthState && !selectedManagedAccountIsUsable) {
      toast.error(
        t("managedAuth.selectedAccountUnavailable", {
          defaultValue: "已绑定账号不存在或需要重新登录，请重新选择账号",
        }),
      );
      return;
    }

    const overridesResult = supportsRequestOverrides
      ? buildLocalProxyRequestOverrides(headersOverride, bodyOverride)
      : {};

    let routeEntries = routes
      .map((route) => ({
        ...route,
        route: route.route.trim(),
        model: route.model.trim(),
        labelOverride: route.labelOverride.trim(),
      }))
      .filter((route) => route.route || route.model);

    if (effectiveMode === "proxy") {
      // 没勾启用的档也存下来（模型名、显示名、最大强度都留着，下次编辑还能看到），
      // 只是不发布；完全没填模型的档不存。一档都不发布时这张卡按直通处理。
      // 某档可单独填 copilot-fusion-auto 走 /auto，其余档照常填具体模型。
      routeEntries = routeEntries.filter((route) => route.model);
    }

    const settingsConfig = clonePlainRecord(initialData?.settingsConfig);
    const env = clonePlainRecord(settingsConfig.env);
    delete env.ANTHROPIC_AUTH_TOKEN;
    delete env.ANTHROPIC_API_KEY;
    settingsConfig.env = usesManagedOAuth
      ? {
          ...env,
          ANTHROPIC_BASE_URL: baseUrl.trim().replace(/\/+$/, ""),
        }
      : {
          ...env,
          ANTHROPIC_BASE_URL: baseUrl.trim().replace(/\/+$/, ""),
          [apiKeyField]: apiKey.trim(),
        };

    const routeMap = routeEntries.reduce<
      Record<string, ClaudeDesktopModelRoute>
    >((acc, route) => {
      acc[route.route] = {
        model:
          effectiveMode === "direct" ? route.route : route.model || route.route,
        labelOverride:
          route.labelOverride ||
          (effectiveMode === "proxy" ? route.model : undefined),
        supports1m: route.supports1m || undefined,
        maxEffort: route.maxEffort || undefined,
        // 启用的档不写这个键，旧版读到时按启用处理；只有停用才落库。
        enabled: route.enabled ? undefined : false,
      };
      return acc;
    }, {});

    const meta: ProviderMeta = {
      ...(initialData?.meta ?? {}),
      claudeDesktopMode: effectiveMode,
      apiFormat:
        activeProviderType === "xai_oauth"
          ? "openai_responses"
          : effectiveMode === "proxy"
            ? savedApiFormat
            : "anthropic",
      // 仅在开启时写入；托管 OAuth 与直连模式下不留标记（与 ProviderForm 同款惯例）。
      isFullUrl: isFullUrl || undefined,
    };

    meta.claudeDesktopModelRoutes = routeMap;
    if (supportsRequestOverrides) {
      meta.customUserAgent = customUserAgent.trim() || undefined;
      meta.billingMultiplier = billingMultiplier.trim() || undefined;
      meta.peakPricing = peakPricing;
      meta.localProxyRequestOverrides = overridesResult.overrides;
      meta.upstreamStreamMode = upstreamStreamModeMeta(upstreamStreamMode);
    }
    if (
      effectiveMode === "proxy" &&
      (meta.apiFormat === "openai_chat" ||
        meta.apiFormat === "openai_responses") &&
      !isOAuthProviderType(activeProviderType) &&
      !usesAutomaticCopilotFormat &&
      reasoningEffort !== "auto"
    ) {
      meta.claudeReasoningEffort = reasoningEffort;
    } else {
      delete meta.claudeReasoningEffort;
    }
    meta.providerType = activeProviderType;
    meta.authBinding =
      activeProviderType === "github_copilot"
        ? {
            source: "managed_account",
            authProvider: "github_copilot",
            accountId: selectedGitHubAccountId ?? undefined,
          }
        : activeProviderType === "codex_oauth"
          ? {
              source: "managed_account",
              authProvider: "codex_oauth",
              accountId: selectedCodexAccountId ?? undefined,
            }
          : activeProviderType === "xai_oauth"
            ? {
                source: "managed_account",
                authProvider: "xai_oauth",
                accountId: selectedXaiAccountId ?? undefined,
              }
            : undefined;
    meta.codexFastMode =
      activeProviderType === "codex_oauth" ? codexFastMode : undefined;

    delete meta.endpointAutoSelect;

    await onSubmit({
      ...values,
      name: values.name.trim(),
      websiteUrl: values.websiteUrl?.trim() ?? "",
      notes: values.notes?.trim() ?? "",
      settingsConfig: JSON.stringify(settingsConfig, null, 2),
      meta,
      presetId: activePreset?.id,
      presetCategory: activePreset?.category,
      isPartner: activePreset?.isPartner,
      partnerPromotionKey: activePreset?.partnerPromotionKey,
    });
  };

  const renderActionButtons = (onAdd: () => void, addLabel: string) => (
    <div className="flex gap-1">
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={handleFetchModels}
        disabled={isFetchingModels}
        className="h-7 gap-1"
      >
        {isFetchingModels ? (
          <Loader2 className="h-3.5 w-3.5 animate-spin" />
        ) : (
          <Download className="h-3.5 w-3.5" />
        )}
        {t("providerForm.fetchModels", { defaultValue: "获取模型" })}
      </Button>
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={onAdd}
        className="h-7 gap-1"
      >
        <Plus className="h-3.5 w-3.5" />
        {addLabel}
      </Button>
    </div>
  );

  return (
    <Form {...form}>
      <form
        id="provider-form"
        // 网址格式不对时 zod 先拦下，其余没填的也要一起标出来
        onSubmit={form.handleSubmit(handleSubmit, blockSave)}
        className="space-y-6"
      >
        {!initialData && (
          <ProviderPresetSelector
            selectedPresetId={selectedPresetId}
            presetEntries={presetEntries}
            onPresetChange={handlePresetChange}
          />
        )}

        <BasicFormFields form={form} nameError={errorFor(NAME_FIELD)} />

        {isOfficial && (
          <div className="rounded-lg border border-border bg-subtle p-3 text-sm text-fg-2">
            {t("claudeDesktop.officialNotice", {
              defaultValue:
                "Claude Desktop 官方供应商使用应用内置的 1P 登录，无需配置 API Key 和接口地址。",
            })}
          </div>
        )}

        {!isOfficial && (
          <>
            {usesManagedOAuth ? (
              <div className="rounded-lg border border-border bg-subtle p-3">
                {activeProviderType === "github_copilot" ? (
                  <CopilotAuthSection
                    mode="select"
                    selectedAccountId={selectedGitHubAccountId}
                    onAccountSelect={setSelectedGitHubAccountId}
                    onManageAccounts={
                      onManageAuthAccounts
                        ? () => onManageAuthAccounts("github_copilot")
                        : undefined
                    }
                  />
                ) : activeProviderType === "codex_oauth" ? (
                  <CodexOAuthSection
                    mode="select"
                    selectedAccountId={selectedCodexAccountId}
                    onAccountSelect={setSelectedCodexAccountId}
                    onManageAccounts={
                      onManageAuthAccounts
                        ? () => onManageAuthAccounts("codex_oauth")
                        : undefined
                    }
                    fastModeEnabled={codexFastMode}
                    onFastModeChange={setCodexFastMode}
                  />
                ) : (
                  <XaiOAuthSection
                    selectedAccountId={selectedXaiAccountId}
                    onAccountSelect={setSelectedXaiAccountId}
                  />
                )}
              </div>
            ) : (
              <ApiKeySection
                value={apiKey}
                onChange={setApiKey}
                required
                error={errorFor("apiKey")}
                shouldShowLink={shouldShowApiKeyLink}
                websiteUrl={apiKeyLinkWebsiteUrl}
                isPartner={apiKeyLinkIsPartner}
                partnerPromotionKey={apiKeyLinkPromotionKey}
              />
            )}

            <EndpointField
              id="baseUrl"
              label={t("providerForm.apiEndpoint")}
              value={baseUrl}
              onChange={(v) => setBaseUrl(v)}
              placeholder={t("providerForm.apiEndpointPlaceholder")}
              hint={
                needsModelMapping && apiFormat === "openai_responses"
                  ? t("providerForm.apiHintResponses")
                  : needsModelMapping && apiFormat === "openai_chat"
                    ? t("providerForm.apiHintOAI")
                    : needsModelMapping && apiFormat === "gemini_native"
                      ? t("providerForm.apiHintGeminiNative")
                      : t("providerForm.apiHint")
              }
              error={errorFor("baseUrl")}
              showManageButton={false}
            />

            {/* 完整 URL 跟着地址框：只对路由模式下的自定义供应商开放
                （托管账号地址由后端固定；直连模式无法表达完整 URL）。 */}
            {!usesManagedOAuth && needsModelMapping && (
              <FullUrlToggle
                checked={isFullUrl}
                onCheckedChange={setIsFullUrl}
                geminiNative={apiFormat === "gemini_native"}
              />
            )}

            <div className="space-y-4 border-l border-border pl-3">
              <div className="flex items-stretch justify-between gap-4">
                <div className="min-w-0 flex-1 space-y-1 pr-3">
                  <Label>
                    {t("claudeDesktop.modelConfigTitle", {
                      defaultValue: "模型配置",
                    })}
                  </Label>
                  <p className="text-xs leading-relaxed text-fg-2">
                    {t("claudeDesktop.modelModeHint", {
                      defaultValue:
                        "如果你的供应商提供原生 Claude 系列模型，可以使用直连；如果是 DeepSeek、Kimi 等第三方模型，请使用模型映射。",
                    })}
                  </p>
                </div>
                <div className="flex shrink-0 items-center gap-2 border-l border-border pl-4">
                  <Label
                    htmlFor={MODEL_MODE_FIELD}
                    className="text-sm font-normal text-fg-2"
                  >
                    {t("claudeDesktop.modelModeLabel", {
                      defaultValue: "接入方式",
                    })}
                  </Label>
                  <Select
                    value={effectiveMode}
                    onValueChange={(value) =>
                      handleModelMappingChange(value === "proxy")
                    }
                    disabled={usesManagedOAuth}
                  >
                    <SelectTrigger
                      id={MODEL_MODE_FIELD}
                      className="w-[156px]"
                      aria-label={t("claudeDesktop.modelModeLabel", {
                        defaultValue: "接入方式",
                      })}
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="direct">
                        {t("claudeDesktop.modelModeDirect", {
                          defaultValue: "直连",
                        })}
                      </SelectItem>
                      <SelectItem value="proxy">
                        {t("claudeDesktop.modelModeProxy", {
                          defaultValue: "模型映射",
                        })}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>
              </div>

              {needsModelMapping && (
                <div className="space-y-4 border-t border-border pt-4">
                  {activeProviderType !== "xai_oauth" && (
                    <div className="space-y-2">
                      <Label>
                        {t("providerForm.apiFormat", {
                          defaultValue: "上游格式",
                        })}
                      </Label>
                      <Select
                        value={apiFormat}
                        disabled={usesAutomaticCopilotFormat}
                        onValueChange={(value) =>
                          setApiFormat(value as ClaudeApiFormat)
                        }
                      >
                        <SelectTrigger
                          className="w-full"
                          aria-label={t("providerForm.apiFormat", {
                            defaultValue: "上游格式",
                          })}
                        >
                          <SelectValue
                            key={
                              usesAutomaticCopilotFormat
                                ? "automatic"
                                : "manual"
                            }
                          >
                            {usesAutomaticCopilotFormat
                              ? t("copilot.automaticFormat")
                              : undefined}
                          </SelectValue>
                        </SelectTrigger>
                        <SelectContent>
                          <SelectItem value="anthropic">
                            {t("providerForm.apiFormatAnthropic", {
                              defaultValue: "Anthropic Messages (原生)",
                            })}
                          </SelectItem>
                          <SelectItem value="openai_chat">
                            {t("providerForm.apiFormatOpenAIChat", {
                              defaultValue:
                                "OpenAI Chat Completions (需开启路由)",
                            })}
                          </SelectItem>
                          <SelectItem value="openai_responses">
                            {t("providerForm.apiFormatOpenAIResponses", {
                              defaultValue: "OpenAI Responses API (需开启路由)",
                            })}
                          </SelectItem>
                          <SelectItem value="gemini_native">
                            {t("providerForm.apiFormatGeminiNative", {
                              defaultValue:
                                "Gemini Native generateContent (需开启路由)",
                            })}
                          </SelectItem>
                        </SelectContent>
                      </Select>
                      {usesAutomaticCopilotFormat && (
                        <p className="text-xs leading-relaxed text-fg-2">
                          {t("copilot.automaticFormatHint")}
                        </p>
                      )}
                    </div>
                  )}

                  {!isOAuthProviderType(activeProviderType) &&
                    !usesAutomaticCopilotFormat &&
                    (apiFormat === "openai_chat" ||
                      apiFormat === "openai_responses") && (
                      <ClaudeReasoningEffortField
                        id="claudeDesktopReasoningEffort"
                        value={reasoningEffort}
                        onChange={setReasoningEffort}
                      />
                    )}

                  <div className="space-y-3">
                    <div className="space-y-1 border-t border-border pt-4">
                      <div className="flex items-center justify-between">
                        <Label
                          className={
                            !canPassThrough ? REQUIRED_LABEL : undefined
                          }
                        >
                          {t("claudeDesktop.routeMapTitle", {
                            defaultValue: "模型映射",
                          })}
                        </Label>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={handleFetchModels}
                          disabled={isFetchingModels}
                          className="h-7 gap-1"
                        >
                          {isFetchingModels ? (
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <Download className="h-3.5 w-3.5" />
                          )}
                          {t("providerForm.fetchModels", {
                            defaultValue: "获取模型",
                          })}
                        </Button>
                      </div>
                      <p className="text-xs leading-relaxed text-fg-2">
                        {t("claudeDesktop.routeMapHint", {
                          defaultValue:
                            "为 Sonnet、Opus、Fable、Haiku 各档分别填写实际请求模型；取消勾选或留空的档不写进映射。最大强度是该模型允许的最高努力程度，更高档位在 Claude Desktop 里会被隐藏。",
                        })}
                      </p>
                      <FieldError
                        field={MODEL_MODE_FIELD}
                        message={errorFor(MODEL_MODE_FIELD)}
                      />
                    </div>

                    <div className="hidden grid-cols-[52px_104px_1fr_1fr_140px_104px] gap-2 px-1 text-xs font-medium text-fg-2 md:grid">
                      <span>
                        {t("claudeDesktop.routeEnabledLabel", {
                          defaultValue: "启用",
                        })}
                      </span>
                      <span>
                        {t("claudeDesktop.routeModelLabel", {
                          defaultValue: "模型角色",
                        })}
                      </span>
                      <span>
                        {t("claudeDesktop.labelOverrideLabel", {
                          defaultValue: "菜单显示名",
                        })}
                      </span>
                      <span>
                        {t("claudeDesktop.upstreamModelLabel", {
                          defaultValue: "实际请求模型",
                        })}
                      </span>
                      <span>
                        {t("claudeDesktop.maxEffortLabel", {
                          defaultValue: "最大强度",
                        })}
                      </span>
                      <span>
                        {t("claudeDesktop.supports1mLabel", {
                          defaultValue: "声明支持 1M",
                        })}
                      </span>
                    </div>
                    {routes.map((route, index) => {
                      const role = routeRoleFromId(route.route);
                      const roleLabel =
                        role === "opus"
                          ? t("claudeDesktop.routeRoleOpus", {
                              defaultValue: "Opus",
                            })
                          : role === "haiku"
                            ? t("claudeDesktop.routeRoleHaiku", {
                                defaultValue: "Haiku",
                              })
                            : role === "fable"
                              ? t("claudeDesktop.routeRoleFable", {
                                  defaultValue: "Fable",
                                })
                              : t("claudeDesktop.routeRoleSonnet", {
                                  defaultValue: "Sonnet",
                                });
                      return (
                        <div
                          key={route.rowId}
                          className="grid grid-cols-1 gap-2 md:grid-cols-[52px_104px_1fr_1fr_140px_104px]"
                        >
                          <label className="flex h-9 items-center justify-center">
                            <Checkbox
                              id={routeEnabledField(route)}
                              {...fieldErrorProps(
                                routeEnabledField(route),
                                errorFor(routeEnabledField(route)),
                              )}
                              checked={route.enabled}
                              onCheckedChange={(checked) =>
                                updateRoute(index, {
                                  enabled: checked === true,
                                })
                              }
                              aria-label={t("claudeDesktop.routeEnabledLabel", {
                                defaultValue: "启用",
                              })}
                            />
                          </label>
                          <div className="flex h-9 items-center rounded-md border border-input bg-subtle px-3 text-sm font-medium text-fg-2">
                            {roleLabel}
                          </div>
                          <ImeSafeInput
                            value={route.labelOverride}
                            disabled={!route.enabled}
                            onValueChange={(next) =>
                              updateRoute(index, {
                                labelOverride: next,
                              })
                            }
                            placeholder="DeepSeek V4.1 Flash"
                          />
                          <div className="space-y-1">
                            <div className="flex gap-1">
                              <ImeSafeInput
                                id={routeField(route)}
                                {...fieldErrorProps(
                                  routeField(route),
                                  errorFor(routeField(route)),
                                )}
                                value={route.model}
                                disabled={!route.enabled}
                                onValueChange={(next) =>
                                  updateRouteModel(index, next)
                                }
                                placeholder="deepseek-flash"
                                className="flex-1"
                              />
                              {dropdownModels.length > 0 && (
                                <ModelDropdown
                                  models={dropdownModels}
                                  disabled={!route.enabled}
                                  onSelect={(id) => {
                                    if (!route.enabled) return;
                                    updateRouteModel(index, id, true);
                                  }}
                                />
                              )}
                            </div>
                            <FieldError
                              field={routeField(route)}
                              message={errorFor(routeField(route))}
                            />
                            <FieldError
                              field={routeEnabledField(route)}
                              message={errorFor(routeEnabledField(route))}
                            />
                          </div>
                          <Select
                            value={route.maxEffort || NO_MAX_EFFORT}
                            disabled={!route.enabled}
                            onValueChange={(value) =>
                              updateRoute(index, {
                                maxEffort: value === NO_MAX_EFFORT ? "" : value,
                              })
                            }
                          >
                            <SelectTrigger
                              aria-label={t("claudeDesktop.maxEffortLabel", {
                                defaultValue: "最大强度",
                              })}
                            >
                              <SelectValue />
                            </SelectTrigger>
                            <SelectContent>
                              <SelectItem value={NO_MAX_EFFORT}>
                                {t("claudeDesktop.maxEffortUnset", {
                                  defaultValue: "不设置",
                                })}
                              </SelectItem>
                              {MAX_EFFORT_OPTIONS.map((effort) => (
                                <SelectItem key={effort} value={effort}>
                                  {t(maxEffortLabelKey(effort))}
                                </SelectItem>
                              ))}
                            </SelectContent>
                          </Select>
                          <label className="flex h-9 items-center gap-2 text-sm text-fg-2">
                            <Checkbox
                              checked={route.supports1m}
                              disabled={!route.enabled}
                              onCheckedChange={(checked) =>
                                updateRoute(index, {
                                  supports1m: checked === true,
                                })
                              }
                            />
                            {t("claudeDesktop.supports1mShort", {
                              defaultValue: "1M",
                            })}
                          </label>
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              {!needsModelMapping && (
                <div className="space-y-3 border-t border-border pt-4">
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <Label>
                      {t("claudeDesktop.directModelListTitle", {
                        defaultValue: "模型列表",
                      })}
                    </Label>
                    {renderActionButtons(
                      () =>
                        setRoutes((current) => [
                          ...current,
                          createRouteRow({
                            route: "",
                            model: "",
                            labelOverride: "",
                            supports1m: false,
                            enabled: true,
                            maxEffort: "",
                          }),
                        ]),
                      t("claudeDesktop.addModel", {
                        defaultValue: "添加模型",
                      }),
                    )}
                  </div>

                  <p className="text-xs leading-relaxed text-fg-2">
                    {t("claudeDesktop.directModelListHint", {
                      defaultValue:
                        "配置 Claude Desktop 可用的 Sonnet、Opus、Fable、Haiku 模型。直连时留空，Claude Desktop 会自动读取 /v1/models；路由模式下留空不会改写已有模型列表，请求按模型名原样直通。勾选 1M 会声明支持 1M 上下文。",
                    })}
                  </p>

                  {routes.length > 0 ? (
                    <div className="space-y-2">
                      {routes.map((route, index) => (
                        <div
                          key={route.rowId}
                          className="grid grid-cols-1 gap-2 md:grid-cols-[1fr_116px_36px]"
                        >
                          <div className="space-y-1">
                            <div className="flex gap-1">
                              <ImeSafeInput
                                id={routeField(route)}
                                {...fieldErrorProps(
                                  routeField(route),
                                  errorFor(routeField(route)),
                                )}
                                value={route.route}
                                onValueChange={(next) =>
                                  updateRoute(index, {
                                    route: next,
                                  })
                                }
                                placeholder="claude-sonnet-5-5"
                                className="flex-1"
                              />
                              {dropdownModels.length > 0 && (
                                <ModelDropdown
                                  models={dropdownModels}
                                  onSelect={(id) =>
                                    updateRoute(index, { route: id })
                                  }
                                />
                              )}
                            </div>
                            <FieldError
                              field={routeField(route)}
                              message={errorFor(routeField(route))}
                            />
                          </div>
                          <label className="flex h-9 items-center gap-2 text-sm text-fg-2">
                            <Checkbox
                              checked={route.supports1m}
                              onCheckedChange={(checked) =>
                                updateRoute(index, {
                                  supports1m: checked === true,
                                })
                              }
                            />
                            {t("claudeDesktop.supports1mShort", {
                              defaultValue: "1M",
                            })}
                          </label>
                          <HoverTip content={t("common.delete")}>
                            <Button
                              aria-label={t("common.delete")}
                              type="button"
                              variant="ghost"
                              size="icon"
                              onClick={() =>
                                setRoutes((current) =>
                                  current.filter((_, i) => i !== index),
                                )
                              }
                            >
                              <Trash2 className="h-4 w-4" />
                            </Button>
                          </HoverTip>
                        </div>
                      ))}
                    </div>
                  ) : null}
                </div>
              )}
            </div>

            {supportsRequestOverrides && (
              <Collapsible
                open={advancedExpanded}
                onOpenChange={setAdvancedExpanded}
                className="rounded-lg border border-border p-4"
              >
                <CollapsibleTrigger asChild>
                  <Button
                    type="button"
                    variant={null}
                    size="sm"
                    className="h-8 w-full justify-start gap-1.5 px-0 text-sm font-medium text-fg-1 hover:opacity-70 active:scale-100"
                  >
                    {advancedExpanded ? (
                      <ChevronDown className="h-4 w-4" />
                    ) : (
                      <ChevronRight className="h-4 w-4" />
                    )}
                    {t("providerForm.advancedOptionsToggle")}
                  </Button>
                </CollapsibleTrigger>
                <CollapsibleContent className="space-y-4 pt-2">
                  <PeakPricingField
                    id="claude-desktop-peak-pricing"
                    value={peakPricing}
                    baseUrl={baseUrl}
                    onChange={setPeakPricing}
                  />
                  <p className="text-xs leading-relaxed text-fg-2">
                    {t("codexConfig.routeOnlySettingsHint", {
                      defaultValue: "以下设置只在路由、聚合模式下生效。",
                    })}
                  </p>
                  <BillingMultiplierField
                    id={BILLING_MULTIPLIER_FIELD}
                    value={billingMultiplier}
                    onChange={setBillingMultiplier}
                  />
                  <CustomUserAgentField
                    id="claude-desktop-custom-user-agent"
                    value={customUserAgent}
                    onChange={setCustomUserAgent}
                    help={t("providerForm.customUserAgentHelp", {
                      defaultValue: "替换转发到供应商的请求里的 User-Agent。",
                    })}
                  />
                  <div className="space-y-3 border-t border-border pt-3">
                    <UpstreamStreamModeField
                      id="claude-desktop-upstream-stream-mode"
                      value={upstreamStreamMode}
                      onChange={setUpstreamStreamMode}
                    />
                    <LocalProxyRequestOverridesField
                      headersJson={headersOverride}
                      bodyJson={bodyOverride}
                      onHeadersJsonChange={setHeadersOverride}
                      onBodyJsonChange={setBodyOverride}
                      help={t("providerForm.localProxyRequestOverridesHelp", {
                        defaultValue: "作用于格式转换后发给上游的请求。",
                      })}
                    />
                  </div>
                </CollapsibleContent>
              </Collapsible>
            )}

            <FormField
              control={form.control}
              name="settingsConfig"
              render={() => (
                <FormItem className="space-y-0">
                  <FormControl>
                    <input type="hidden" />
                  </FormControl>
                  <FormMessage />
                </FormItem>
              )}
            />
          </>
        )}

        {showButtons && (
          <div className="flex justify-end gap-2">
            <Button variant="outline" type="button" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" disabled={form.formState.isSubmitting}>
              {submitLabel}
            </Button>
          </div>
        )}
      </form>
    </Form>
  );
}
