import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import type { ManagedAuthAccount } from "@/lib/api/auth";
import { ManagedBoundAccountLine } from "./shared/ManagedBoundAccountLine";
import {
  ManagedAccountSelect,
  useManagedAccounts,
} from "./shared/ManagedAccountSelect";

interface GrokDesktopAccountSelectProps {
  value: string | null;
  onChange: (accountId: string | null, account?: ManagedAuthAccount) => void;
  /** 打开授权中心添加或管理桌面端账号 */
  onManageAccounts?: () => void;
}

function DesktopAccountHint({ accountId }: { accountId: string }) {
  const { t } = useTranslation();
  const { data, isSuccess } = useManagedAccounts("grokbuild_desktop_account");
  if (!isSuccess) return null;
  const account = data?.accounts.find((a) => a.id === accountId);
  const text = t("provider.form.grokDesktopAccount.cardHint", {
    defaultValue: "桌面端：{{account}}",
    account:
      account?.login ??
      t("provider.form.managedAccount.missing", {
        defaultValue: "不在这台电脑上的账号",
      }),
  });
  if (!account) {
    return (
      <span className="-ms-1 inline-flex items-center gap-1 text-warning-text">
        <span>·</span>
        <AlertTriangle className="h-3 w-3 shrink-0" />
        <span>{text}</span>
      </span>
    );
  }
  return <span className="-ms-1">· {text}</span>;
}

/** 绑了账号的 Grok 官方卡副标题 */
export function GrokBoundAccountLine({
  plan,
  desktopAccountId,
  ...props
}: {
  accountId: string;
  providerName: string;
  note?: string;
  /** 订阅套餐名（如「SuperGrok」「SuperGrok Heavy」）；额度未启用或未查到时不传 */
  plan?: string | null;
  desktopAccountId?: string | null;
}) {
  const { t } = useTranslation();
  return (
    <ManagedBoundAccountLine
      {...props}
      authProvider="xai_oauth"
      accountNoun={t("provider.form.grokAccount.xaiAccount", {
        defaultValue: "xAI 账号",
      })}
      plan={plan ? () => plan : undefined}
      hint={
        desktopAccountId ? (
          <DesktopAccountHint accountId={desktopAccountId} />
        ) : undefined
      }
    />
  );
}

/** 没绑 CLI 的 xAI 账号、只联动了桌面端账号的官方卡副标题：桌面端账号不写在主账号的位置 */
export function GrokDesktopBoundAccountLine({
  accountId,
  note,
}: {
  accountId: string;
  note?: string;
}) {
  const { t } = useTranslation();
  return (
    <div className="mt-0.5 flex min-w-0 items-center gap-2 text-caption text-fg-2">
      <span className="min-w-0 truncate" title={note}>
        {note ??
          t("provider.form.officialManaged.unboundAccount", {
            defaultValue: "未绑定官方账号",
          })}
      </span>
      <span className="shrink-0">
        <DesktopAccountHint accountId={accountId} />
      </span>
    </div>
  );
}

/** Grok 官方卡可选联动的 Grok Build Desktop 登录快照 */
export function GrokDesktopAccountSelect(props: GrokDesktopAccountSelectProps) {
  const { t } = useTranslation();
  return (
    <ManagedAccountSelect
      {...props}
      authProvider="grokbuild_desktop_account"
      label={t("provider.form.grokDesktopAccount.label", {
        defaultValue: "联动 Grok Build Desktop 账号",
      })}
      labels={{
        follow: t("provider.form.grokDesktopAccount.default", {
          defaultValue: "不联动桌面端",
        }),
        followDescription: t(
          "provider.form.grokDesktopAccount.defaultDescription",
          {
            defaultValue: "切换到这张卡时，桌面端的登录保持不变",
          },
        ),
        manage: t("provider.form.grokDesktopAccount.manage", {
          defaultValue: "管理 Grok Build Desktop 账号",
        }),
      }}
      help={t("provider.form.grokDesktopAccount.help", {
        defaultValue:
          "切换到这张卡时，Grok Build Desktop 也换成选中的账号。切换前要先关闭桌面端。",
      })}
    />
  );
}
