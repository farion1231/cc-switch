import React, { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import {
  agyAuthStatusQuery,
  syncAgyLoginOnWindowFocus,
  useAgyAccountLastQuota,
} from "@/lib/query/subscription";
import { subscribeWindowFocus } from "@/lib/windowActivity";
import {
  quotaRows,
  SubscriptionQuotaView,
} from "@/components/SubscriptionQuotaFooter";
import { QuotaBars, QuotaLines } from "@/components/quota/QuotaLines";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";
import {
  agyReadOnlyCopy,
  useAgyLiveAccountQuota,
  type AgyReadOnlyReason,
} from "@/components/quota/useAgyLiveQuota";
import type { SubscriptionQuota } from "@/types/subscription";

interface AgyAccountQuotaFooterProps {
  accountId: string;
  inline?: boolean;
  /** 是否为当前激活的供应商 */
  isCurrent?: boolean;
  autoQueryInterval?: number;
}

function renderReadOnlySnapshot(
  t: TFunction,
  locale: string,
  display: ReturnType<typeof useQuotaDisplay>,
  inline: boolean,
  snapshot: SubscriptionQuota | undefined,
  reason: AgyReadOnlyReason,
) {
  const { note, hint } = agyReadOnlyCopy(t, reason);
  const hasRows = Boolean(
    snapshot?.success &&
      quotaRows(t, snapshot, locale, { inline, display }).length > 0,
  );
  if (hasRows && snapshot) {
    return (
      <SubscriptionQuotaView
        quota={snapshot}
        loading={false}
        refreshable={false}
        refreshHint={hint}
        showUpdatedAt={inline}
        hideReset={inline}
        appIdForExpiredHint="agy"
        inline={inline}
        display={display}
      />
    );
  }
  if (inline) {
    return (
      <QuotaLines
        lines={[
          { key: `agy_${reason}`, left: Infinity, tone: "muted", text: note },
        ]}
        queriedAt={null}
        refreshHint={hint}
      />
    );
  }
  return (
    <QuotaBars
      className="mt-3"
      title={t("subscription.title")}
      rows={[]}
      footer={<p className="text-caption text-fg-3">{note}</p>}
    />
  );
}

/**
 * 状态待加载 / 非当前登录号 / 第三方网关启用时的只读视图：纯本地读盘 `last_quota`，不读钥匙串、
 * 不广播伪缓存事件、不提供刷新按钮；卡片保留原生两行档位与多档明细下拉弹窗，并省略行尾重置倒计时
 * （快照时间保留在明细弹窗标题右侧与悬停提示中）。
 * `reason === "pending"` 时无快照返回 null 防闪烁，状态就绪若仍为只读则原地更新、不卸载 DOM。
 */
function ReadOnlyAgyQuotaFooter({
  accountId,
  inline,
  reason,
}: {
  accountId: string;
  inline: boolean;
  reason: AgyReadOnlyReason | "pending";
}) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const { data: lastQuota, isPending } = useAgyAccountLastQuota(accountId);
  const snapshot = lastQuota?.success ? lastQuota : undefined;
  if (reason === "pending") {
    if (
      !snapshot ||
      quotaRows(t, snapshot, i18n.language, { inline, display }).length === 0
    ) {
      return null;
    }
    return (
      <SubscriptionQuotaView
        quota={snapshot}
        loading={false}
        refreshable={false}
        showUpdatedAt={inline}
        hideReset={inline}
        appIdForExpiredHint="agy"
        inline={inline}
        display={display}
      />
    );
  }
  if (isPending && !snapshot) return null;
  return renderReadOnlySnapshot(
    t,
    i18n.language,
    display,
    inline,
    snapshot,
    reason,
  );
}

function LiveAgyQuotaFooter({
  accountId,
  inline,
  isCurrent,
  autoQueryInterval,
}: {
  accountId: string;
  inline: boolean;
  isCurrent: boolean;
  autoQueryInterval: number;
}) {
  const { t, i18n } = useTranslation();
  const display = useQuotaDisplay();
  const {
    quota,
    lastQuotaLoading,
    loading,
    gatewayRace,
    preferredRowsQuota,
    autoFailed,
    idle,
    handleRefresh,
  } = useAgyLiveAccountQuota({
    accountId,
    display,
    inline,
    autoQuery: isCurrent && autoQueryInterval > 0,
    autoQueryIntervalMinutes: autoQueryInterval,
    keepSnapshotOnAutoFailure: false,
  });

  if (gatewayRace) {
    if (lastQuotaLoading && !preferredRowsQuota) return null;
    return renderReadOnlySnapshot(
      t,
      i18n.language,
      display,
      inline,
      preferredRowsQuota,
      "gateway_in_use",
    );
  }

  if (!preferredRowsQuota && !lastQuotaLoading && quota?.gatewayInUse) {
    const gatewayCopy = agyReadOnlyCopy(t, "gateway_in_use");
    if (inline) {
      return (
        <QuotaLines
          lines={[
            {
              key: "agy_gateway_in_use",
              left: Infinity,
              tone: "muted",
              text: gatewayCopy.note,
            },
          ]}
          queriedAt={null}
          loading={loading}
          onRefresh={handleRefresh}
        />
      );
    }
    return (
      <QuotaBars
        className="mt-3"
        title={t("subscription.title")}
        rows={[]}
        loading={loading}
        onRefresh={handleRefresh}
        footer={<p className="text-caption text-fg-3">{gatewayCopy.note}</p>}
      />
    );
  }

  // 手动模式与自动查询加载中优先展示较新的本地/实时成功快照；
  // 自动模式下实时查询失败时直接透出失败与原因，不再用无常驻时间戳的旧快照掩盖；
  // 当前可刷新号拿到 not_found 时与授权中心一致展示失败与可点 ↻，不把整块额度隐藏掉。
  let displayQuota: SubscriptionQuota | undefined;
  if (preferredRowsQuota && !autoFailed) {
    displayQuota = preferredRowsQuota;
  } else if (lastQuotaLoading && !autoFailed) {
    displayQuota = undefined;
  } else if (quota?.credentialStatus === "not_found") {
    displayQuota = {
      ...quota,
      credentialStatus: "valid",
      success: false,
      error: t("authCenter.agy.quotaNotFound", {
        defaultValue: "未检测到 agy 或登录状态已变化，请重试。",
      }),
    };
  } else {
    displayQuota = quota;
  }

  return (
    <SubscriptionQuotaView
      quota={displayQuota}
      loading={loading}
      refetch={handleRefresh}
      idle={idle}
      appIdForExpiredHint="agy"
      inline={inline}
      display={display}
    />
  );
}

/**
 * 绑了授权中心账号的 Antigravity 官方卡：与授权中心遵循同一套单活查额度规范。
 * 只有 agy 当前登录号且未开第三方网关时可实时刷新（并优先回显本地快照）；
 * 非当前号或第三方网关启用时纯本地读盘快照，隐藏 ↻ 并保留原生两行档位与多档明细下拉弹窗，
 * 省略行尾倒计时并在明细弹窗与悬停提示中标出快照时间。
 */
const AgyAccountQuotaFooter: React.FC<AgyAccountQuotaFooterProps> = ({
  accountId,
  inline = false,
  isCurrent = false,
  autoQueryInterval = 0,
}) => {
  const queryClient = useQueryClient();
  // 和授权中心共用同一份账号状态缓存：default_account_id 是当前登录号，gateway_in_use 标识第三方网关是否启用
  const { data: authStatus } = useQuery(agyAuthStatusQuery);
  useEffect(
    () =>
      subscribeWindowFocus(() => void syncAgyLoginOnWindowFocus(queryClient)),
    [queryClient],
  );

  if (authStatus === undefined) {
    return (
      <ReadOnlyAgyQuotaFooter
        accountId={accountId}
        inline={inline}
        reason="pending"
      />
    );
  }

  const isSignedIn = authStatus.default_account_id === accountId;
  const gatewayInUse = authStatus.gateway_in_use === true;
  if (!isSignedIn || gatewayInUse) {
    return (
      <ReadOnlyAgyQuotaFooter
        accountId={accountId}
        inline={inline}
        reason={isSignedIn && gatewayInUse ? "gateway_in_use" : "not_current"}
      />
    );
  }

  return (
    <LiveAgyQuotaFooter
      accountId={accountId}
      inline={inline}
      isCurrent={isCurrent}
      autoQueryInterval={autoQueryInterval}
    />
  );
};

export default AgyAccountQuotaFooter;
