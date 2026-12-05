import { useMemo, useState, useEffect, type ReactNode } from "react";
import { GripVertical, ChevronDown, ChevronUp } from "lucide-react";
import { useTranslation } from "react-i18next";
import type {
  DraggableAttributes,
  DraggableSyntheticListeners,
} from "@dnd-kit/core";
import type { Provider } from "@/types";
import type { AppId } from "@/lib/api";
import type { CardAccount } from "@/lib/api/providers";
import { cn } from "@/lib/utils";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { HoverTip } from "@/components/ui/hover-tip";
import { ClaudeBoundAccountLine } from "@/components/providers/forms/ClaudeOfficialSection";
import { GrokBoundAccountLine } from "@/components/providers/forms/GrokOfficialAccount";
import { claudePlanLabel } from "@/lib/claudePlan";
import { useClaudeDefaultPlan } from "@/lib/query/subscription";
import { useQuotaPlan } from "@/lib/query/accountPlans";
import { useProviderCardInfo } from "@/lib/query/quotaSource";
import { ProviderQuotaFooter } from "@/components/quota/ProviderQuotaFooter";
import { quotaCardPlanQuery } from "@/components/quota/quotaRegistry";
import { extractProviderBaseUrl } from "@/utils/codexConfigUtils";
import { copilotByokConfigOf, copilotEnvOf } from "@/config/copilotConfig";
import { supportsConnectivityCheck } from "@/utils/providerCapabilities";
import { useProviderHealth } from "@/lib/query/failover";
import { useCardQuotaView } from "@/lib/query/quotaView";
import { isPastShownUntil } from "@/components/quota/presentationViews";
import { resolveProviderIcon } from "@/utils/providerIcon";
import { WorkBuddyOfficialAccountLine } from "@/components/providers/WorkBuddyOfficialAccountLine";
import {
  AgyOfficialSubtitle,
  CodebuddyOfficialAccountLine,
  CodexOauthAccountLine,
  CopilotAccountSubtitle,
  XaiAccountSubtitle,
} from "./ProviderCardAccountLines";
import { ProviderCardActions } from "./ProviderCardActions";
import {
  terminalAvailable,
  terminalIsIsolated,
  terminalNeedsRoute,
} from "./OpenTerminalDialog";
import type { CardChip, CardPresentation, CardTone } from "./presentation";
import { appHas } from "@/config/appSpecs";

interface DragHandleProps {
  attributes: DraggableAttributes;
  listeners: DraggableSyntheticListeners;
  isDragging: boolean;
}

interface ProviderCardProps {
  provider: Provider;
  appId: AppId;
  /** 卡片怎么画：模式色、状态 / 按钮、徽标（由列表按模式算好） */
  presentation: CardPresentation;
  /** 用来决定官方订阅 / OAuth 额度是否自动查询 */
  isCurrent: boolean;
  onEdit: (provider: Provider) => void;
  onDelete: (provider: Provider) => void;
  onConfigureUsage?: (provider: Provider) => void;
  onOpenWebsite: (url: string) => void;
  onDuplicate?: (provider: Provider) => void;
  onTest?: (provider: Provider) => void;
  onOpenTerminal?: (provider: Provider) => void;
  isTesting?: boolean;
  dragHandleProps?: DragHandleProps;
}

/** 当前那张：模式色边框 + 淡底；共存式应用的默认那家同直连色。 */
const TONE_CLASS: Record<CardTone, string> = {
  direct: "border-direct-border bg-direct-soft",
  route: "border-route-border bg-route-soft",
  stack: "border-stack-border bg-stack-soft",
};

const CHIP_CLASS: Record<CardChip["tone"], string> = {
  outline: "border border-border-strong text-fg-2",
  direct: "bg-direct-soft text-direct-text",
  route: "bg-route-soft text-route-text",
  stack: "bg-stack-soft text-stack-text",
  success: "bg-success-soft text-success-text",
  warning: "bg-warning-soft text-warning-text",
  danger: "bg-danger-soft text-danger-text",
};

export function CardChipBadge({ chip }: { chip: CardChip }) {
  return (
    <span
      title={chip.title}
      className={cn(
        "inline-flex h-[18px] shrink-0 items-center whitespace-nowrap rounded-full px-1.5 text-badge",
        CHIP_CLASS[chip.tone],
        chip.title && "cursor-help",
      )}
    >
      {chip.label}
    </span>
  );
}

function HealthChip({
  consecutiveFailures,
  isHealthy,
}: {
  consecutiveFailures: number;
  isHealthy?: boolean;
}) {
  const { t } = useTranslation();
  const chip: CardChip =
    consecutiveFailures === 0
      ? { key: "health", label: t("health.operational"), tone: "success" }
      : isHealthy !== false
        ? { key: "health", label: t("health.degraded"), tone: "warning" }
        : { key: "health", label: t("health.circuitOpen"), tone: "danger" };
  return <CardChipBadge chip={chip} />;
}

/** Copilot CLI 卡片显示模型（`COPILOT_MODEL`），自带模型卡再带上地址。 */
function extractCopilotSummary(
  provider: Provider,
  official: boolean,
): string | null {
  // 官方卡写的是 --model；自带模型卡写 providers.json 里的第一个模型（打开终端用它）和地址
  if (official) {
    return copilotEnvOf(provider.settingsConfig).COPILOT_MODEL?.trim() || null;
  }
  const { provider: node, models } = copilotByokConfigOf(
    provider.settingsConfig,
  );
  const ids = models.map((model) => model.id.trim()).filter(Boolean);
  const model = ids.length > 1 ? `${ids[0]} +${ids.length - 1}` : ids[0];
  const baseUrl = node.baseUrl.trim();
  if (model && baseUrl) return `${model} · ${baseUrl}`;
  return model || baseUrl || null;
}

const extractApiUrl = (provider: Provider, fallbackText: string) => {
  if (provider.notes?.trim()) {
    return provider.notes.trim();
  }

  if (provider.websiteUrl) {
    return provider.websiteUrl;
  }

  return extractProviderBaseUrl(provider.settingsConfig) ?? fallbackText;
};

export function ProviderCard({
  provider,
  appId,
  presentation,
  isCurrent,
  onEdit,
  onDelete,
  onConfigureUsage,
  onOpenWebsite,
  onDuplicate,
  onTest,
  onOpenTerminal,
  isTesting,
  dragHandleProps,
}: ProviderCardProps) {
  const { t } = useTranslation();
  // 这张卡是谁的（是不是官方卡、用哪个账号、按哪种卡画、有没有用量配置入口）和额度属于谁
  // 都由后端解析好随列表下发；怎么查、怎么画、套餐读哪份缓存在额度登记表里。
  const { identity, quotaSource } = useProviderCardInfo(appId, provider.id);
  const quotaDisplay = quotaSource?.display ?? null;
  const isOfficial = identity.official;
  const manualNote = provider.notes?.trim() || undefined;

  const { data: health } = useProviderHealth(
    provider.id,
    appId,
    Boolean(presentation.showHealth) && appHas(appId, "localProxy"),
  );

  const fallbackUrlText = t("provider.notConfigured", {
    defaultValue: "未配置接口地址",
  });

  const displayUrl = useMemo(() => {
    return extractApiUrl(provider, fallbackUrlText);
  }, [provider, fallbackUrlText]);

  const copilotSummary = useMemo(
    () =>
      appId === "copilot" ? extractCopilotSummary(provider, isOfficial) : null,
    [appId, provider, isOfficial],
  );

  const isClickableUrl = useMemo(() => {
    if (provider.notes?.trim()) {
      return false;
    }
    if (displayUrl === fallbackUrlText) {
      return false;
    }
    return true;
  }, [provider.notes, displayUrl, fallbackUrlText]);

  // 没绑账号的 Claude 官方卡用 Claude Code 的默认登录：开了额度查询时，地址后面跟默认登录的套餐
  const showClaudeDefaultPlan =
    appId === "claude" && quotaDisplay?.kind === "clientLogin";
  const { data: claudeDefaultPlan } = useClaudeDefaultPlan(
    showClaudeDefaultPlan,
  );
  const claudeDefaultPlanLabel = showClaudeDefaultPlan
    ? claudePlanLabel(
        t,
        claudeDefaultPlan?.subscriptionType,
        claudeDefaultPlan?.rateLimitTier,
      )
    : null;

  // 副标题末尾的套餐：读右边额度那个查询的缓存，额度查到才有。
  // Claude 官方卡另有写法（claudeDefaultPlanLabel / ClaudeBoundAccountLine）
  const planQuery = quotaCardPlanQuery(appId, quotaSource);
  const quotaPlan = useQuotaPlan(planQuery?.queryKey ?? null);
  const subtitlePlan = claudeDefaultPlanLabel ?? quotaPlan;
  const planSuffix = (className = "-ms-1") =>
    subtitlePlan ? (
      <span className={cn("shrink-0", className)}>· {subtitlePlan}</span>
    ) : null;

  // 脚本额度有多个套餐时卡片可以展开。展开判定必须和额度区用同一个来源：
  // 禁用的 React Query observer 仍会返回同 key 的旧缓存。
  const multiPlanScript =
    quotaDisplay?.kind === "script" && quotaDisplay.multiPlan;
  const { data: usageView } = useCardQuotaView(appId, provider.id, {
    enabled: multiPlanScript,
    autoQueryIntervalMinutes: quotaSource?.autoQueryMinutes ?? 0,
  });
  // 模型里的 plans 是脚本结果的每一条（没查成时为空）
  const planCount =
    usageView && !isPastShownUntil(usageView) ? usageView.plans.length : 0;
  const hasMultiplePlans = multiPlanScript && planCount > 1;

  const [isExpanded, setIsExpanded] = useState(false);
  const expandLabel = isExpanded
    ? t("usage.collapse", { defaultValue: "收起" })
    : t("usage.expand", { defaultValue: "展开" });

  useEffect(() => {
    if (hasMultiplePlans) {
      setIsExpanded(true);
    }
  }, [hasMultiplePlans]);

  const handleOpenWebsite = () => {
    if (!isClickableUrl) {
      return;
    }
    onOpenWebsite(displayUrl);
  };

  const defaultUrlSubtitle =
    displayUrl && subtitlePlan ? (
      <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
        <button
          type="button"
          onClick={handleOpenWebsite}
          className={cn(
            "inline-flex min-w-0 items-center overflow-hidden text-start",
            isClickableUrl
              ? "cursor-pointer decoration-border-strong underline-offset-[3px] hover:underline"
              : "cursor-default",
          )}
          title={displayUrl}
          disabled={!isClickableUrl}
        >
          <span className="min-w-0 truncate">{displayUrl}</span>
        </button>
        {planSuffix()}
      </div>
    ) : displayUrl ? (
      <button
        type="button"
        onClick={handleOpenWebsite}
        className={cn(
          "mt-0.5 inline-flex max-w-full items-center overflow-hidden text-start text-caption text-fg-2",
          isClickableUrl
            ? "cursor-pointer decoration-border-strong underline-offset-[3px] hover:underline"
            : "cursor-default",
        )}
        title={displayUrl}
        disabled={!isClickableUrl}
      >
        <span className="min-w-0 truncate">{displayUrl}</span>
      </button>
    ) : null;
  /** 写这个账号的副标题；读不到（且不是卡上绑的号）时画 `fallback`。 */
  const accountSubtitle = (
    account: CardAccount | null,
    fallback: ReactNode,
  ): ReactNode => {
    switch (account?.service) {
      case "copilot":
        return (
          <CopilotAccountSubtitle
            providerName={provider.name}
            account={account}
            manualNote={manualNote}
            planSuffix={planSuffix()}
            fallback={fallback}
          />
        );
      case "xai":
        return (
          <XaiAccountSubtitle
            providerName={provider.name}
            account={account}
            manualNote={manualNote}
            planSuffix={planSuffix()}
            fallback={fallback}
          />
        );
      case "codex":
        return (
          <CodexOauthAccountLine
            provider={provider}
            accountId={account.accountId}
            manualNote={manualNote}
            planSuffix={planSuffix()}
            onEdit={onEdit}
          />
        );
      default:
        return fallback;
    }
  };
  const modelSubtitle = copilotSummary ? (
    <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-caption text-fg-2">
      <span className="min-w-0 truncate" title={copilotSummary}>
        {copilotSummary}
      </span>
      {planSuffix("-ms-0.5")}
    </div>
  ) : null;
  const boundAccountId = identity.account?.accountId ?? null;
  // 副标题按后端给的卡片种类画，不读卡上的字段判断
  const renderSubtitle = (): ReactNode => {
    switch (identity.kind) {
      case "codebuddyOfficial":
        return (
          <CodebuddyOfficialAccountLine
            provider={provider}
            accountId={boundAccountId}
            manualNote={manualNote}
            onEdit={onEdit}
          />
        );
      case "workbuddyOfficial":
        return (
          <WorkBuddyOfficialAccountLine
            provider={provider}
            accountId={boundAccountId}
            onEdit={onEdit}
          />
        );
      case "codexNativeLogin":
        return (
          <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
            <span className="min-w-0 truncate" title={manualNote}>
              {manualNote ??
                t("codex.followCodexLoginDescription", {
                  defaultValue: "账号会随 Codex CLI 当前登录变化",
                })}
            </span>
            {planSuffix()}
          </div>
        );
      case "codexAccount":
      case "codexOAuth":
        return accountSubtitle(identity.account, defaultUrlSubtitle);
      case "grokAccount":
        return boundAccountId ? (
          <GrokBoundAccountLine
            accountId={boundAccountId}
            providerName={provider.name}
            note={manualNote}
            plan={subtitlePlan}
          />
        ) : (
          defaultUrlSubtitle
        );
      case "claudeAccount":
        return boundAccountId ? (
          <ClaudeBoundAccountLine
            accountId={boundAccountId}
            providerName={provider.name}
            note={manualNote}
            showPlan={quotaDisplay?.kind === "claudeAccount"}
          />
        ) : (
          defaultUrlSubtitle
        );
      // 写所用的账号（绑定的，或 agy 当前登着的）
      case "agyOfficial":
        return (
          <AgyOfficialSubtitle
            accountId={boundAccountId}
            manualNote={manualNote}
            planSuffix={planSuffix("-ms-0.5")}
            fallback={accountSubtitle(
              identity.subtitleFallback,
              defaultUrlSubtitle,
            )}
          />
        );
      // Copilot 反代卡、xAI OAuth 卡：副标题（官网地址的位置）写所用的账号，账号读不到就
      // 保留原来的网址
      case "copilotProxy":
      case "xaiOAuth":
        return (
          modelSubtitle ??
          accountSubtitle(
            identity.account,
            accountSubtitle(identity.subtitleFallback, defaultUrlSubtitle),
          )
        );
      case "plain":
      case "copilotCliOfficial":
      case "kimiOfficial":
        return modelSubtitle ?? defaultUrlSubtitle;
      default:
        // 后端加了种类而这里没画时 typecheck 报错；版本对不上时照普通卡画
        identity.kind satisfies never;
        return modelSubtitle ?? defaultUrlSubtitle;
    }
  };
  const renderQuota = () => {
    if (!quotaSource) return null;
    // 多套餐的脚本额度：卡片上只写个数，各套餐在下面展开
    if (hasMultiplePlans) {
      return (
        <span className="text-caption text-fg-2">
          {t("usage.multiplePlans", {
            count: planCount,
            defaultValue: `${planCount} 个套餐`,
          })}
        </span>
      );
    }
    return (
      <ProviderQuotaFooter
        appId={appId}
        provider={provider}
        source={quotaSource}
        isCurrent={isCurrent}
      />
    );
  };

  return (
    <div
      data-tour="provider-card"
      className={cn(
        "group relative rounded-panel border transition-[border-color,box-shadow,background-color] duration-150",
        presentation.tone
          ? TONE_CLASS[presentation.tone]
          : "border-border bg-surface hover:border-border-strong hover:shadow-v7-sm",
        dragHandleProps?.isDragging && "cursor-grabbing shadow-v7-md",
      )}
    >
      <div className="flex min-h-card items-center gap-3 py-card-y pe-3 ps-2">
        {dragHandleProps ? (
          <button
            type="button"
            className={cn(
              "flex h-6 w-4 shrink-0 cursor-grab items-center justify-center text-fg-3 opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 active:cursor-grabbing",
              dragHandleProps.isDragging && "cursor-grabbing opacity-100",
            )}
            aria-label={t("provider.dragHandle")}
            {...dragHandleProps.attributes}
            {...dragHandleProps.listeners}
          >
            <GripVertical className="h-4 w-4" />
          </button>
        ) : (
          <span className="w-4 shrink-0" />
        )}

        <ProviderIconBox
          icon={resolveProviderIcon(appId, provider.icon, provider.iconColor)}
          name={provider.name}
          color={provider.iconColor}
          className={cn(
            // 不再垫白底：单色 / 近黑笔画的图标跟随文字色（ProviderIcon 里换成 currentColor），
            // 自带底色的 tile 图标铺满整框
            "bg-transparent text-fg-1",
            presentation.dim && "opacity-60",
          )}
          fallbackClassName="bg-transparent text-fg-2"
        />

        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-1.5">
            <h3
              className={cn(
                "m-0 min-w-0 truncate text-strong",
                presentation.dim ? "text-fg-2" : "text-fg-1",
              )}
              title={provider.name}
            >
              {provider.name}
            </h3>
            {presentation.chips.map((chip) => (
              <CardChipBadge key={chip.key} chip={chip} />
            ))}
            {presentation.showHealth && health && (
              <HealthChip
                consecutiveFailures={health.consecutive_failures}
                isHealthy={health.is_healthy}
              />
            )}
          </div>

          {renderSubtitle()}
        </div>

        <div className="flex shrink-0 items-center gap-3">
          {/* 额度列宽度随密度变化（见 QuotaLines 与 --w-quota-*） */}
          <div className="max-w-[calc(var(--w-quota-text,136px)+var(--w-quota-reset,52px)+20px)] text-end">
            <div className="flex items-center justify-end gap-1">
              {renderQuota()}
              {hasMultiplePlans && (
                <HoverTip content={expandLabel}>
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      setIsExpanded(!isExpanded);
                    }}
                    className="shrink-0 rounded-control p-1 text-fg-3 transition-colors hover:bg-subtle hover:text-fg-1"
                    aria-label={expandLabel}
                    aria-expanded={isExpanded}
                  >
                    {isExpanded ? (
                      <ChevronUp size={14} />
                    ) : (
                      <ChevronDown size={14} />
                    )}
                  </button>
                </HoverTip>
              )}
            </div>
          </div>
          <ProviderCardActions
            providerName={provider.name}
            presentation={presentation}
            onEdit={() => onEdit(provider)}
            onDelete={() => onDelete(provider)}
            onDuplicate={
              // CodeBuddy 的卡片 ID 就是 models.json 里的模型 id（发给上游的模型名），副本只能换一个
              // 不存在的 id 且编辑时改不了；官方登录卡另建即可，所以 CodeBuddy 不提供复制
              onDuplicate &&
              !((appId === "kimi" || appId === "qoder") && isOfficial) &&
              appId !== "codebuddy"
                ? () => onDuplicate(provider)
                : undefined
            }
            onTest={
              onTest && supportsConnectivityCheck(appId, provider)
                ? () => onTest(provider)
                : undefined
            }
            isTesting={isTesting}
            onConfigureUsage={
              identity.usage.configurable && onConfigureUsage
                ? () => onConfigureUsage(provider)
                : undefined
            }
            onOpenTerminal={
              onOpenTerminal && terminalAvailable(provider, appId, isCurrent)
                ? () => onOpenTerminal(provider)
                : undefined
            }
            openTerminalIsolated={terminalIsIsolated(provider, appId)}
            openTerminalDisabledReason={
              terminalNeedsRoute(provider, appId)
                ? t("provider.openTerminalNeedsRoute")
                : // Copilot 自带模型卡要先写进 providers.json，终端才能用 --model 选到它
                  appId === "copilot" &&
                    !isOfficial &&
                    provider.meta?.liveConfigManaged !== true
                  ? t("copilot.terminalNeedsAdd")
                  : undefined
            }
          />
        </div>
      </div>

      {isExpanded && hasMultiplePlans && quotaSource && (
        <div className="mx-4 mb-3 border-t border-border pt-3">
          <ProviderQuotaFooter
            appId={appId}
            provider={provider}
            source={quotaSource}
            isCurrent={isCurrent}
            expanded
          />
        </div>
      )}
    </div>
  );
}
