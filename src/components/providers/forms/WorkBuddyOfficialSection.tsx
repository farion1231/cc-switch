import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ExternalLink } from "lucide-react";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import type { ManagedAuthAccount } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Notice } from "@/components/ui/notice";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { extractErrorMessage } from "@/utils/errorUtils";
import { WORKBUDDY_ACCOUNT_AUTH_PROVIDER } from "@/config/workbuddyOfficialMeta";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
  workbuddyAccountIdEdition,
  workbuddyAppName,
  workbuddyDataDirDisplay,
  workbuddyLiveKey,
  workbuddyStatusKey,
} from "@/components/providers/workbuddyOfficial";
import { openWorkBuddyApp } from "@/components/providers/useWorkBuddyOfficial";
import { workbuddyPlanLabel } from "@/components/settings/auth/workbuddyPlan";
import { WorkBuddyAccountQuota } from "@/components/settings/auth/AccountQuota";

interface WorkBuddyOfficialSectionProps {
  /** 绑定的账号 id；null 表示还没选 */
  value: string | null;
  onChange: (account: ManagedAuthAccount) => void;
}

/**
 * 「WorkBuddy 官方登录」卡的账号区：从授权中心已收录的当前版本 WorkBuddy 账号里选一个绑定。
 * 当前登着、但还没收录的号只提示，用户点「收录」才收进来。要加新号时，「登录另一个账号」让
 * 对应客户端下次打开停在登录页，登录后新号会自动收录进列表。
 */
export function WorkBuddyOfficialSection({
  value,
  onChange,
}: WorkBuddyOfficialSectionProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const edition = useWorkBuddyEdition();
  const queryEnabled = Boolean(edition);
  const appName = workbuddyAppName(edition ?? "cn");
  const dataDir = workbuddyDataDirDisplay(edition ?? "cn");
  // 读状态不收录没见过的号；点过「登录另一个账号」后新登录的号会被收录，轮询让它出现在下拉里
  const { data: status, isSuccess } = useQuery({
    queryKey: workbuddyStatusKey(edition),
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    enabled: queryEnabled,
    staleTime: 30_000,
    refetchInterval: queryEnabled ? 5_000 : false,
  });
  const { data: live } = useQuery({
    queryKey: workbuddyLiveKey(edition),
    queryFn: authApi.workbuddyAccountLiveState,
    enabled: queryEnabled,
    refetchInterval: queryEnabled ? 5_000 : false,
  });
  const activeStatus = queryEnabled ? status : undefined;
  const activeLive = queryEnabled ? live : undefined;
  const accounts = activeStatus?.accounts ?? [];
  const currentId = activeStatus?.default_account_id ?? null;
  const boundEdition = value ? workbuddyAccountIdEdition(value) : null;
  const otherEdition = Boolean(
    boundEdition && edition && boundEdition !== edition,
  );
  const missing =
    !otherEdition &&
    value !== null &&
    queryEnabled &&
    isSuccess &&
    !accounts.some((a) => a.id === value);
  const selected = accounts.find((account) => account.id === value) ?? null;
  const targetRunning = activeLive?.running ?? false;
  const noClientDetected =
    activeLive !== undefined &&
    activeLive.installed === false &&
    accounts.length === 0 &&
    !activeLive.signedIn;

  // 新卡还没选账号时默认选当前版本现在登着的号（没有就选第一个能用的）
  useEffect(() => {
    if (!edition || value !== null || accounts.length === 0) return;
    const usable = accounts.filter((account) => !account.requires_reauth);
    const pick =
      usable.find(
        (account) => account.is_default || account.id === currentId,
      ) ?? usable[0];
    if (pick) onChange(pick);
  }, [edition, value, accounts, currentId, onChange]);

  const refresh = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY }),
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY }),
    ]);

  const prepare = useMutation({
    mutationFn: () =>
      authApi.workbuddyAccountPrepareNewLogin(undefined, edition),
    onSuccess: async () => {
      toast.success(
        t("workbuddy.official.preparedNewLoginEdition", {
          defaultValue:
            "已收录当前账号，{{app}} 打开后会停在登录页。登录另一个账号后，它会自动出现在账号列表里。",
          app: appName,
        }),
        {
          closeButton: true,
        },
      );
      await refresh();
      await openWorkBuddyApp(edition);
    },
    onError: async (error) => {
      toast.error(extractErrorMessage(error) || String(error));
      await refresh();
    },
  });

  const importCurrent = useMutation({
    mutationFn: () => authApi.workbuddyAccountImportCurrent(edition),
    onSuccess: async (result) => {
      await refresh();
      // 还没选账号时直接绑上刚收录的号
      if (value === null && !result.account.requires_reauth) {
        onChange(result.account);
      }
    },
    onError: async (error) => {
      toast.error(extractErrorMessage(error) || String(error));
      await refresh();
    },
  });
  const uncollectedLogin =
    activeLive?.signedIn && activeLive.recognized && !activeLive.imported
      ? (activeLive.uncollectedLogin ?? appName)
      : null;
  const accountLabel = (account: ManagedAuthAccount) => {
    const parts = [
      account.login,
      ...(account.account_kind
        ? [workbuddyPlanLabel(t, account.account_kind)]
        : []),
    ];
    return parts.join(" · ");
  };

  return (
    <div className="space-y-3">
      {edition && (
        <p className="text-caption text-fg-2">
          {t("workbuddy.editionHint", {
            defaultValue: "当前管理 {{app}}，可在「应用」页切换版本。",
            app: appName,
          })}
        </p>
      )}
      <div className="space-y-2">
        <Label htmlFor="workbuddy-official-account">
          {t("workbuddy.official.account")}
        </Label>
        <Select
          value={value ?? undefined}
          onValueChange={(next) => {
            // Radix Select 在表单里可能回报空串，忽略
            const account = accounts.find((item) => item.id === next);
            if (account) onChange(account);
          }}
          disabled={accounts.length === 0 && !missing && !otherEdition}
        >
          <SelectTrigger id="workbuddy-official-account">
            <SelectValue
              placeholder={
                isSuccess && accounts.length === 0
                  ? t("workbuddy.official.noAccounts")
                  : t("workbuddy.official.chooseAccount")
              }
            />
          </SelectTrigger>
          <SelectContent>
            {accounts.map((account) => {
              const inUse = account.is_default || account.id === currentId;
              return (
                <SelectItem
                  key={account.id}
                  value={account.id}
                  disabled={account.requires_reauth}
                >
                  {accountLabel(account)}
                  {inUse
                    ? ` (${t("authCenter.inUseBy", { app: appName })})`
                    : ""}
                </SelectItem>
              );
            })}
            {otherEdition && boundEdition && value && (
              <SelectItem value={value} disabled>
                {t("workbuddy.official.otherEditionHint", {
                  app: workbuddyAppName(boundEdition),
                })}
              </SelectItem>
            )}
            {missing && value && (
              <SelectItem value={value} disabled>
                {t("workbuddy.official.accountDeleted")}
              </SelectItem>
            )}
          </SelectContent>
        </Select>
        <p
          className={
            missing || otherEdition
              ? "text-caption text-warning-text"
              : "text-caption text-fg-2"
          }
        >
          {otherEdition && boundEdition
            ? t("workbuddy.official.otherEditionHint", {
                app: workbuddyAppName(boundEdition),
              })
            : missing
              ? t("workbuddy.official.accountDeleted")
              : t("workbuddy.official.accountHelp")}
        </p>
        {selected && (
          <div className="flex items-center gap-3 rounded-control border border-border px-3 py-2">
            <span className="min-w-0 flex-1 truncate text-caption text-fg-2">
              {t("workbuddy.quota.title")}
            </span>
            <WorkBuddyAccountQuota
              accountId={selected.id}
              login={selected.login}
            />
          </div>
        )}
      </div>

      {uncollectedLogin && (
        <Notice
          tone="neutral"
          title={t("authCenter.workbuddy.notImportedTitle", {
            defaultValue: "{{app}} 当前登着 {{login}}，还没收录到这里。",
            app: appName,
            login: uncollectedLogin,
          })}
          actions={
            <Button
              type="button"
              variant="neutral"
              size="compact"
              disabled={importCurrent.isPending}
              onClick={() => importCurrent.mutate()}
            >
              {t("authCenter.workbuddy.importNow")}
            </Button>
          }
        />
      )}

      <Notice
        tone={noClientDetected ? "warning" : "neutral"}
        title={
          noClientDetected
            ? t("workbuddy.official.notInstalledTitle", {
                defaultValue: "未检测到 {{app}} 客户端",
                app: appName,
              })
            : isSuccess && accounts.length === 0
              ? t("workbuddy.official.emptyTitle")
              : t("workbuddy.official.addAnotherTitle")
        }
        actions={
          <>
            <Button
              type="button"
              variant="neutral"
              size="compact"
              disabled={!edition || prepare.isPending || targetRunning}
              onClick={() => prepare.mutate()}
            >
              {t("authCenter.workbuddy.prepareNewLogin")}
            </Button>
            <Button
              type="button"
              variant="quiet"
              size="compact"
              className="gap-1"
              disabled={!edition}
              onClick={() => void openWorkBuddyApp(edition)}
            >
              <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
              {t("authCenter.workbuddy.openEdition", {
                defaultValue: "打开 {{app}}",
                app: appName,
              })}
            </Button>
          </>
        }
      >
        {noClientDetected
          ? t("workbuddy.official.notInstalledBody", {
              defaultValue:
                "未在本机找到 {{app}}（{{dir}}）的安装或登录记录。安装并登录后回到这里点「添加账号」，或在「应用」页切换版本。",
              app: appName,
              dir: dataDir,
            })
          : targetRunning
            ? t("workbuddy.official.addAnotherRunningEdition", {
                defaultValue:
                  "{{app}} 正在运行：先完全退出它（含菜单栏/托盘），再点「登录另一个账号」。",
                app: appName,
              })
            : isSuccess && accounts.length === 0
              ? t("workbuddy.official.emptyBodyEdition", {
                  defaultValue:
                    "点「登录另一个账号」，在 {{app}} 里登录后，账号会自动收录到这里。",
                  app: appName,
                })
              : t("workbuddy.official.addAnotherBody")}
      </Notice>
    </div>
  );
}
