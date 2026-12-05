import { useId, type ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { HoverTip } from "@/components/ui/hover-tip";
import {
  ResetSlot,
  TONE_FILL,
  TONE_TEXT,
  TonedText,
  useNow,
} from "@/components/quota/QuotaLines";
import { useQuotaViewContext } from "@/components/quota/useQuotaDisplay";
import {
  QuotaBreakdownChevron,
  QuotaBreakdownRow,
} from "@/components/quota/QuotaBreakdown";
import {
  barPercent,
  countdownStr,
  formatRelativeTime,
  lineHint,
  type QuotaLine,
} from "@/components/quota/quotaRules";
import { accountQuotaRegistration } from "@/components/quota/quotaRegistry";
import type {
  QuotaQueryState,
  QuotaRow,
  QuotaView,
  QuotaViewContext,
} from "@/components/quota/quotaView";
import type {
  QuotaAccountService,
  QuotaPresentation,
} from "@/lib/api/subscription";

/** 额度列要画的东西：转行函数的结果（见 {@link QuotaView}），再加还没有结果时的「正在查询」 */
type AccountQuotaState =
  | { kind: "rows"; rows: QuotaRow[] }
  | { kind: "failed"; reason: string }
  | { kind: "note"; text: string }
  | { kind: "loading" }
  | null;

interface AccountQuotaColumnProps {
  /** 账号名，拼进刷新按钮的无障碍名字 */
  login: string;
  state: AccountQuotaState;
  queriedAt?: number | null;
  loading: boolean;
  onRefresh: () => void;
  /** 只手动查询、还没查过：写一句「点刷新查询额度」，留着 ↻ */
  idle?: boolean;
  /** 禁用右侧 ↻ 刷新按钮但保留占位，维持列对齐 */
  refreshDisabled?: boolean;
  /** 覆盖 ↻ 的悬停提示（如非当前账号说明为什么不能刷新） */
  refreshHint?: string;
}

/**
 * 授权中心账号行右侧的额度（v7 Auth 画板）：额度条（条和数字按设置写剩余或已用，
 * 平时 --chart-1；不到 20% 换 warning，用完换 danger）+ 右边的「x 分钟前 ↻」。
 * 条、数值、倒计时三格宽度由 .auth-quota-col 变量控制（随界面密度联动），倒计时格没有也留着，
 * 条的宽度只随分组卡片宽度变（见 index.css）；档名格按最长的档名放宽（56–112），
 * 短档名不再留出一大块空白、把账号名挤短。
 * 打开页面时查一次，不轮询；↻ 手动重查。
 */
export function AccountQuotaColumn({
  login,
  state,
  queriedAt,
  loading,
  onRefresh,
  idle = false,
  refreshDisabled = false,
  refreshHint,
}: AccountQuotaColumnProps) {
  const { t } = useTranslation();
  const now = useNow(
    Boolean(queriedAt) ||
      (state?.kind === "rows" && state.rows.some(({ line }) => line.resetsAt)),
  );
  // 只手动查询、还没查过：留一句提示和 ↻，不然这一行什么都没有，看不出能查
  if (!state && idle) {
    state = { kind: "note", text: t("quota.manualIdle") };
  }
  if (!state) return null;
  // 倒计时格始终留着（没有重置时间就空着），别的号的条才不会因此变宽或挪位
  const resetCell = (line: QuotaLine) => (
    <ResetSlot
      countdown={countdownStr(line.resetsAt, now)}
      className="w-[var(--auth-quota-reset)]"
    />
  );

  return (
    <>
      <div
        className={cn(
          "auth-quota-col flex shrink-0 flex-col gap-0.5",
          // 不是额度条时收紧到最小列宽，长原因截断，不把列撑宽
          state.kind !== "rows" && "auth-quota-col-static",
        )}
      >
        {state.kind === "rows" &&
          state.rows.map(({ label, line }) =>
            line.breakdown ? (
              <QuotaBreakdownRow
                key={line.key}
                line={line}
                breakdown={line.breakdown}
                className={ROW_CLASS}
              >
                <QuotaRowCells
                  label={label}
                  line={line}
                  trailing={<QuotaBreakdownChevron />}
                />
                {resetCell(line)}
              </QuotaBreakdownRow>
            ) : (
              <div
                key={line.key}
                title={lineHint(t, line, now)}
                className={ROW_CLASS}
              >
                <QuotaRowCells label={label} line={line} />
                {resetCell(line)}
              </div>
            ),
          )}
        {state.kind === "failed" && (
          <>
            <span className="h-[18px] text-caption font-medium text-danger-text">
              {t("quota.failed", { defaultValue: "额度查询失败" })}
            </span>
            <span
              className="truncate text-caption text-fg-3"
              title={state.reason}
            >
              {state.reason}
            </span>
          </>
        )}
        {state.kind === "note" && (
          // 写在额度行数值那一格：右边让出倒计时格和间距，和别的号的数值对齐；
          // max-w 必须减去右外边距，否则 flex-col 下 max-w-full 会把超长译文向左侧溢出、盖住账号名
          <span
            title={state.text}
            className="me-[calc(var(--auth-quota-reset)+var(--auth-quota-gap))] max-w-[calc(100%-var(--auth-quota-reset)-var(--auth-quota-gap))] truncate self-end text-caption text-fg-3"
          >
            {state.text}
          </span>
        )}
        {state.kind === "loading" && (
          <span className="text-caption text-fg-3">
            {t("authCenter.quota.loading", { defaultValue: "正在查询额度…" })}
          </span>
        )}
      </div>
      <QuotaRefreshCell
        login={login}
        queriedAt={queriedAt}
        loading={loading}
        onRefresh={onRefresh}
        disabled={refreshDisabled}
        hint={refreshHint}
      />
    </>
  );
}

interface QuotaRefreshCellProps {
  /** 账号名，拼进刷新按钮的无障碍名字 */
  login: string;
  queriedAt?: number | null;
  loading: boolean;
  onRefresh: () => void;
  /** 禁用刷新按钮但保留占位与悬停提示 */
  disabled?: boolean;
  /** 覆盖刷新按钮的悬停提示，默认「刷新额度」 */
  hint?: string;
}

/**
 * 额度列右边的「x 分钟前 ↻」。各服务的账号行共用，刷新按钮的位置和样式一致；
 * 不是额度条的服务（DeepSeek 账号的余额）也直接用它。
 */
export function QuotaRefreshCell({
  login,
  queriedAt,
  loading,
  onRefresh,
  disabled = false,
  hint,
}: QuotaRefreshCellProps) {
  const { t } = useTranslation();
  const now = useNow(Boolean(queriedAt));
  const agoId = useId();
  const ago = queriedAt ? formatRelativeTime(queriedAt, now, t) : "";
  const isDisabled = loading || disabled;

  return (
    // 刷新中不换文字（只转圈），格子宽度只随「x 分钟前」变；最小宽度放得下中日文最长的
    // 「45 分钟前」（见 .auth-quota-refresh），时间跳档、刷新前后都不把额度条推得横向抖动
    <div className="auth-quota-refresh flex shrink-0 items-center justify-end gap-0.5 whitespace-nowrap text-caption text-fg-3">
      <span id={agoId}>{ago}</span>
      <HoverTip
        content={
          hint ?? t("authCenter.quota.refresh", { defaultValue: "刷新额度" })
        }
      >
        <button
          type="button"
          aria-label={t("authCenter.quota.refreshAria", {
            defaultValue: "刷新 {{login}} 的额度",
            login,
          })}
          aria-disabled={isDisabled}
          aria-busy={loading}
          aria-describedby={ago ? agoId : undefined}
          onClick={() => {
            if (!isDisabled) onRefresh();
          }}
          className="flex h-6 w-6 shrink-0 items-center justify-center rounded-control text-fg-2 transition-colors hover:bg-subtle hover:text-fg-1 aria-disabled:cursor-not-allowed aria-disabled:opacity-45 aria-disabled:hover:bg-transparent aria-disabled:hover:text-fg-2"
        >
          <RefreshCw
            className={cn(
              "h-[13px] w-[13px]",
              loading && "motion-safe:animate-spin",
            )}
            strokeWidth={1.5}
          />
        </button>
      </HoverTip>
    </div>
  );
}

const ROW_CLASS =
  "flex h-[18px] items-center gap-[var(--auth-quota-gap)] text-caption";

/** 一行额度：档名 + 额度条（或一句说明）+ 剩余 */
function QuotaRowCells({
  label,
  line,
  trailing,
}: {
  label: string;
  line: QuotaLine;
  /** 跟在说明文字后面的小图标（可点开的行用） */
  trailing?: ReactNode;
}) {
  const width = barPercent(line);
  const value = line.value ?? line.text;
  return (
    <>
      {/* 按内容放宽，列内各行一起撑到最长的档名（最宽 112，更长的截断，悬停看全名）；下限保住短档名不被长说明挤成省略号 */}
      <span
        title={label}
        className="min-w-[3.5em] flex-auto truncate whitespace-nowrap text-fg-2"
      >
        {label}
      </span>
      {/* 说明文字至少和条一样宽，舒适模式字大了放不下「12月2日到期」时往左借空间；超过上限后由内层截断 */}
      {line.caption ? (
        <span
          title={line.caption}
          className="flex min-w-[var(--auth-quota-bar)] max-w-[132px] shrink items-center gap-0.5 text-fg-3"
        >
          <span className="min-w-0 truncate">{line.caption}</span>
          {trailing}
        </span>
      ) : (
        <span
          role="meter"
          aria-label={`${label}: ${value}`}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={Math.round(width)}
          className="relative h-1 w-[var(--auth-quota-bar)] shrink-0 overflow-hidden rounded-full bg-chart-grid"
        >
          <span
            className={cn(
              "absolute inset-y-0 start-0 rounded-full",
              TONE_FILL[line.tone],
            )}
            style={{ width: `${width}%` }}
          />
        </span>
      )}
      {/* 旁边已有额度条，正常时数值不上色 */}
      {/* 至少占 --auth-quota-value 宽以对齐常规文案；长译文不截断，直接撑宽该格 */}
      <span className="min-w-[var(--auth-quota-value)] shrink-0 whitespace-nowrap text-end tabular-nums text-fg-1">
        <TonedText
          text={value}
          line={line}
          className={line.tone === "normal" ? "" : TONE_TEXT[line.tone]}
        />
      </span>
    </>
  );
}

interface AccountQuotaProps {
  /** 授权中心的账号服务（同后端 `QuotaAccountService`） */
  service: QuotaAccountService;
  accountId: string;
  /** 账号名，拼进刷新按钮的无障碍名字 */
  login: string;
  /**
   * 这个号是不是该服务现在登着的。只有明确传 false、且该服务登记了只读查询时才有区别
   * （Antigravity：非当前号只读切走前的快照，↻ 置灰）
   */
  isCurrent?: boolean;
  /** 额度行标签用套餐名；授权中心把套餐放在账号第二行，传 false 只写「积分」 */
  planInLabel?: boolean;
}

/**
 * 授权中心账号行右侧的额度：怎么查、怎么转成额度行都从额度登记表取，这里不按服务分支。
 * 打开页面时查一次，不轮询；点 ↻ 手动重查。
 */
export function AccountQuota({
  service,
  accountId,
  login,
  isCurrent,
  planInLabel,
}: AccountQuotaProps) {
  const entry = accountQuotaRegistration(service);
  // 没登记的账号服务：这一列不画，列表其余部分照常
  if (!entry) return null;
  const inactive =
    isCurrent === false ? entry.account.useInactiveQuota : undefined;
  return (
    <RegisteredAccountQuota
      // 两种查询是两组 hook：切换时重挂
      key={inactive ? "inactive" : "live"}
      useQuota={inactive ?? entry.account.useQuota}
      toView={entry.toView}
      accountId={accountId}
      login={login}
      planInLabel={planInLabel}
    />
  );
}

function RegisteredAccountQuota({
  useQuota,
  toView,
  accountId,
  login,
  planInLabel,
}: {
  useQuota: (accountId: string) => QuotaQueryState<QuotaPresentation>;
  toView: (ctx: QuotaViewContext, view: QuotaPresentation) => QuotaView;
  accountId: string;
  login: string;
  planInLabel?: boolean;
}) {
  const ctx = useQuotaViewContext("account", { planInLabel });
  const query = useQuota(accountId);
  const view = query.data !== undefined ? toView(ctx, query.data) : null;
  const state: AccountQuotaState =
    view ??
    (query.emptyNote
      ? { kind: "note", text: query.emptyNote }
      : query.data !== undefined
        ? null
        : query.failure
          ? { kind: "failed", reason: query.failure }
          : query.loading
            ? { kind: "loading" }
            : null);
  return (
    <AccountQuotaColumn
      login={login}
      state={state}
      // 没画出这份数据时不写它的更新时间
      queriedAt={view ? (query.queriedAt ?? null) : null}
      loading={query.loading}
      onRefresh={() => void query.refetch()}
      idle={query.manualIdle}
      refreshDisabled={query.refreshDisabled}
      refreshHint={query.refreshHint}
    />
  );
}
