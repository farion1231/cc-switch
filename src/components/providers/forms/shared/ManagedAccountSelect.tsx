import React from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { AlertTriangle, Plus } from "lucide-react";
import { managedAuthStatusQuery } from "@/lib/query/managedAuth";
import type { ManagedAuthAccount, ManagedAuthProvider } from "@/lib/api/auth";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectSeparator,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";

const DEFAULT_LOGIN = "__default__";
const MANAGE_ACCOUNTS = "__manage_accounts__";

/** 授权中心里某一类账号（和授权中心、各官方卡共用同一个查询缓存） */
export function useManagedAccounts(authProvider: ManagedAuthProvider) {
  return useQuery(managedAuthStatusQuery(authProvider));
}

interface ManagedAccountSelectLabels {
  /** 「跟随 xx 登录」 */
  follow: string;
  /** 跟随登录一项后面的说明 */
  followDescription: string;
  /** 「添加或管理 xx 账号」 */
  manage: string;
}

interface ManagedAccountSelectProps {
  authProvider: ManagedAuthProvider;
  value: string | null;
  onChange: (accountId: string | null, account?: ManagedAuthAccount) => void;
  /** 打开授权中心添加或管理账号 */
  onManageAccounts?: () => void;
  labels: ManagedAccountSelectLabels;
  /** 选择框标签（默认为「登录方式」） */
  label?: string;
  /** 选择框下面的说明 */
  help: React.ReactNode;
}

/**
 * 从授权中心选一个账号，现在只有 Grok 官方卡的「联动桌面端账号」用它（官方卡自己的登录账号
 * 一张卡绑一个，不在卡片里换）。「添加或管理」打开授权中心，最下面是不绑号。
 */
export function ManagedAccountSelect({
  authProvider,
  value,
  onChange,
  onManageAccounts,
  labels,
  label: customLabel,
  help,
}: ManagedAccountSelectProps) {
  const { t } = useTranslation();
  const { data } = useManagedAccounts(authProvider);
  const accounts = data?.accounts ?? [];
  const selected = accounts.find((a) => a.id === value);
  // 绑的号不在这台电脑上（别的设备同步来的、或已删掉）时也要显示出来，别悄悄改成跟随登录
  const missing = value !== null && !selected;
  const missingLabel = t("provider.form.managedAccount.missing", {
    defaultValue: "不在这台电脑上的账号",
  });
  const label =
    customLabel ??
    t("provider.form.managedAccount.label", {
      defaultValue: "登录方式",
    });
  const itemClass =
    "min-w-0 overflow-hidden py-2 pl-6 [&>span:last-child]:min-w-0 [&>span:last-child]:flex-1 [&>span:last-child]:overflow-hidden";

  return (
    <div className="space-y-2.5">
      <Label className="text-sm font-medium text-fg-1">{label}</Label>
      {/* 和上面的「官方账号」（OfficialAccountManagedInfo）同一种面板 */}
      <div className="space-y-2 rounded-panel border border-border bg-subtle/40 px-3.5 py-3">
        <Select
          value={value ?? DEFAULT_LOGIN}
          onValueChange={(next) => {
            // Radix Select 在表单里可能回报空串，忽略
            if (!next) return;
            if (next === MANAGE_ACCOUNTS) {
              onManageAccounts?.();
              return;
            }
            if (next === DEFAULT_LOGIN) {
              onChange(null);
              return;
            }
            onChange(
              next,
              accounts.find((a) => a.id === next),
            );
          }}
        >
          <SelectTrigger aria-label={label}>
            <span
              className="min-w-0 flex-1 truncate text-left"
              title={selected?.login}
            >
              <SelectValue>
                {/* 加载中也给字符串：children 为 undefined 时 Radix 会把选项文字
                  portal 进来，之后换成文字会和 React 抢着删节点 */}
                {value === null
                  ? labels.follow
                  : (selected?.login ?? (data ? missingLabel : ""))}
              </SelectValue>
            </span>
          </SelectTrigger>
          <SelectContent className="w-[var(--radix-select-trigger-width)] max-w-[var(--radix-select-content-available-width)]">
            {accounts.map((account, index) => (
              <React.Fragment key={account.id}>
                <SelectItem
                  value={account.id}
                  disabled={account.requires_reauth}
                  className={itemClass}
                >
                  <div className="flex min-w-0 items-center gap-2">
                    <span aria-hidden className="h-4 w-4 shrink-0" />
                    <span
                      className="min-w-0 truncate text-sm font-medium leading-5"
                      title={account.login}
                    >
                      {account.login}
                    </span>
                    {account.requires_reauth && (
                      <span className="ml-1 inline-flex shrink-0 items-center gap-1 text-xs text-warning-text">
                        <AlertTriangle className="h-3 w-3" />
                        {t("provider.form.managedAccount.reauthBadge", {
                          defaultValue: "需要重新登录",
                        })}
                      </span>
                    )}
                  </div>
                </SelectItem>
                {(index < accounts.length - 1 || onManageAccounts) && (
                  <SelectSeparator className="mx-2 my-0 bg-border/60" />
                )}
              </React.Fragment>
            ))}
            {missing && (
              <SelectItem value={value} className={itemClass}>
                <div className="flex min-w-0 items-center gap-2">
                  <span aria-hidden className="h-4 w-4 shrink-0" />
                  <span className="min-w-0 truncate text-sm font-medium leading-5 text-warning-text">
                    {missingLabel}
                  </span>
                </div>
              </SelectItem>
            )}
            {onManageAccounts && (
              <SelectItem value={MANAGE_ACCOUNTS} className="py-2 pl-6">
                <div className="flex items-center gap-2">
                  <Plus className="h-4 w-4 shrink-0 text-fg-2" />
                  <span className="truncate text-sm font-medium leading-5">
                    {labels.manage}
                  </span>
                </div>
              </SelectItem>
            )}
            {(accounts.length > 0 || missing || onManageAccounts) && (
              <SelectSeparator className="my-1.5 bg-border" />
            )}
            <SelectItem value={DEFAULT_LOGIN} className={itemClass}>
              <div className="flex min-w-0 items-center gap-2">
                <span aria-hidden className="h-4 w-4 shrink-0" />
                <span className="shrink-0 text-sm font-medium leading-5">
                  {labels.follow}
                </span>
                <span className="min-w-0 truncate text-sm leading-5 text-fg-2">
                  {labels.followDescription}
                </span>
              </div>
            </SelectItem>
          </SelectContent>
        </Select>
        <p className="text-caption text-fg-2">{help}</p>
      </div>
    </div>
  );
}
