import { useTranslation } from "react-i18next";
import { AlertTriangle } from "lucide-react";
import type { ManagedAuthAccount } from "@/lib/api/auth";
import {
  ManagedAccountSelect,
  ManagedBoundAccountLine,
  useManagedAccounts,
} from "./shared/ManagedAccountSelect";

interface GrokAccountSelectProps {
  value: string | null;
  onChange: (accountId: string | null, account?: ManagedAuthAccount) => void;
  /** 打开授权中心添加或管理 xAI 账号 */
  onManageAccounts?: () => void;
}

/** Grok 官方卡的登录方式：授权中心的 xAI 账号，或跟随 Grok CLI 登录（~/.grok/auth.json，不绑号）。 */
export function GrokAccountSelect(props: GrokAccountSelectProps) {
  const { t } = useTranslation();
  return (
    <ManagedAccountSelect
      {...props}
      authProvider="xai_oauth"
      labels={{
        follow: t("provider.form.grokAccount.default", {
          defaultValue: "跟随 Grok CLI 登录",
        }),
        followDescription: t("provider.form.grokAccount.defaultDescription", {
          defaultValue: "账号会随 Grok CLI 当前登录变化",
        }),
        manage: t("provider.form.grokAccount.manage", {
          defaultValue: "添加或管理 xAI 账号",
        }),
      }}
      help={t("provider.form.grokAccount.help", {
        defaultValue:
          "切到这张卡后，Grok CLI 的登录（~/.grok/auth.json）会换成选中的账号；原来登录的号会先收进授权中心，切回「跟随 Grok CLI 登录」的卡时还原。",
      })}
    />
  );
}

function DesktopAccountHint({ accountId }: { accountId: string }) {
  const { t } = useTranslation();
  const { data, isSuccess } = useManagedAccounts("grokbuild_desktop_account");
  if (!isSuccess) return null;
  const account = data?.accounts.find((a) => a.id === accountId);
  if (!account) {
    return (
      <span className="-ms-1 inline-flex items-center gap-1 text-warning-text">
        <span>· Desktop:</span>
        <AlertTriangle className="h-3 w-3 shrink-0" />
        <span>
          {t("provider.form.managedAccount.missing", {
            defaultValue: "不在这台电脑上的账号",
          })}
        </span>
      </span>
    );
  }
  return <span className="-ms-1">· Desktop: {account.login}</span>;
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

/** 仅绑了 Grok Build Desktop 账号（未绑 CLI xAI 账号）的官方卡副标题 */
export function GrokDesktopBoundAccountLine({
  accountId,
  providerName,
  note,
}: {
  accountId: string;
  providerName: string;
  note?: string;
}) {
  const { t } = useTranslation();
  return (
    <ManagedBoundAccountLine
      authProvider="grokbuild_desktop_account"
      accountId={accountId}
      providerName={providerName}
      note={note}
      accountNoun={t("provider.form.grokDesktopAccount.noun", {
        defaultValue: "Desktop 账号",
      })}
      hint={
        <span className="-ms-1 text-fg-2">
          ·{" "}
          {t("provider.form.grokDesktopAccount.badge", {
            defaultValue: "Desktop",
          })}
        </span>
      }
    />
  );
}

/** Grok 官方卡可选联动的 Grok Build Desktop 登录快照 */
export function GrokDesktopAccountSelect(props: GrokAccountSelectProps) {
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
            defaultValue: "切换此卡时保持桌面端当前登录不变",
          },
        ),
        manage: t("provider.form.grokDesktopAccount.manage", {
          defaultValue: "管理 Desktop 账号",
        }),
      }}
      help={t("provider.form.grokDesktopAccount.help", {
        defaultValue:
          "绑定后，切换到此官方卡时会同步将 Grok Build Desktop 切换到选中的账号（需先手动关闭桌面端）。",
      })}
    />
  );
}
