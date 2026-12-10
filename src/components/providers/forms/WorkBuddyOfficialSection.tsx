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
import {
  workbuddyAppName,
  workbuddyEditionFromDomain,
} from "@/config/workbuddy";
import { useWorkBuddyEdition } from "@/hooks/useWorkBuddyEdition";
import {
  WORKBUDDY_LIVE_KEY,
  WORKBUDDY_STATUS_KEY,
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
 * 「WorkBuddy 官方登录」卡的账号区：从授权中心已收录的 WorkBuddy 账号里选一个绑定。WorkBuddy
 * 现在登着、但还没收录的号只提示，用户点「收录」才收进来。要加新号时，「登录另一个账号」让
 * WorkBuddy 下次打开停在登录页，登录后新号会自动收录进列表。
 */
export function WorkBuddyOfficialSection({
  value,
  onChange,
}: WorkBuddyOfficialSectionProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const preferredEdition = useWorkBuddyEdition();
  // 读状态不收录没见过的号；点过「登录另一个账号」后新登录的号会被收录，轮询让它出现在下拉里
  const statusQuery = useQuery({
    queryKey: WORKBUDDY_STATUS_KEY,
    queryFn: () => authApi.authGetStatus(WORKBUDDY_ACCOUNT_AUTH_PROVIDER),
    staleTime: 30_000,
    refetchInterval: 5_000,
  });
  const selected =
    statusQuery.data?.accounts.find((account) => account.id === value) ?? null;
  // 已有绑定跟随账号所属版本；新卡（或绑定已删除）才使用设置中的默认版本。
  // 账号仍在加载时不猜版本，以免把另一客户端的状态缓存或用来发起登录。
  const edition = selected
    ? workbuddyEditionFromDomain(selected.github_domain)
    : value === null || statusQuery.isSuccess
      ? preferredEdition
      : undefined;
  const editionReady = Boolean(edition);
  const appName = workbuddyAppName(edition);
  const liveQuery = useQuery({
    queryKey: edition ? [...WORKBUDDY_LIVE_KEY, edition] : WORKBUDDY_LIVE_KEY,
    queryFn: () => authApi.workbuddyAccountLiveState(edition),
    enabled: editionReady,
    refetchInterval: 5_000,
  });
  const isSuccess = editionReady && statusQuery.isSuccess;
  const live = editionReady ? liveQuery.data : undefined;
  const accounts =
    statusQuery.data?.accounts.filter(
      (account) =>
        workbuddyEditionFromDomain(account.github_domain) === edition,
    ) ?? [];
  const currentId = accounts.find((account) => account.is_default)?.id ?? null;
  const missing =
    value !== null && isSuccess && !accounts.some((a) => a.id === value);

  // 新卡还没选账号时默认选 WorkBuddy 现在登着的号（没有就选第一个能用的）
  useEffect(() => {
    if (value !== null || accounts.length === 0) return;
    const usable = accounts.filter((account) => !account.requires_reauth);
    const pick =
      usable.find((account) => account.id === currentId) ?? usable[0];
    if (pick) onChange(pick);
  }, [value, accounts, currentId, onChange]);

  const refresh = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_STATUS_KEY }),
      queryClient.invalidateQueries({ queryKey: WORKBUDDY_LIVE_KEY }),
    ]);

  const prepare = useMutation({
    mutationFn: () =>
      authApi.workbuddyAccountPrepareNewLogin(undefined, edition),
    onSuccess: async () => {
      toast.success(t("workbuddy.official.preparedNewLogin"), {
        closeButton: true,
      });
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
  const uncollected =
    live?.signedIn && live.recognized && !live.imported
      ? (live.uncollectedLogin ?? "WorkBuddy")
      : null;

  const accountLabel = (account: ManagedAuthAccount) =>
    account.account_kind
      ? `${account.login} · ${workbuddyPlanLabel(t, account.account_kind)}`
      : account.login;

  return (
    <div className="space-y-3">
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
          disabled={accounts.length === 0 && !missing}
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
            {accounts.map((account) => (
              <SelectItem
                key={account.id}
                value={account.id}
                disabled={account.requires_reauth}
              >
                {accountLabel(account)}
                {account.id === currentId
                  ? ` (${t("authCenter.inUseBy", { app: appName })})`
                  : ""}
              </SelectItem>
            ))}
            {missing && value && (
              <SelectItem value={value} disabled>
                {t("workbuddy.official.accountDeleted")}
              </SelectItem>
            )}
          </SelectContent>
        </Select>
        <p
          className={
            missing
              ? "text-caption text-warning-text"
              : "text-caption text-fg-2"
          }
        >
          {missing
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

      {uncollected && (
        <Notice
          tone="neutral"
          title={t("authCenter.workbuddy.notImportedTitle", {
            login: uncollected,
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
        tone="neutral"
        title={
          isSuccess && accounts.length === 0
            ? t("workbuddy.official.emptyTitle")
            : t("workbuddy.official.addAnotherTitle")
        }
        actions={
          <>
            <Button
              type="button"
              variant="neutral"
              size="compact"
              disabled={
                !editionReady || prepare.isPending || live?.running === true
              }
              onClick={() => prepare.mutate()}
            >
              {t("authCenter.workbuddy.prepareNewLogin")}
            </Button>
            <Button
              type="button"
              variant="quiet"
              size="compact"
              className="gap-1"
              disabled={!editionReady}
              onClick={() => void openWorkBuddyApp(edition)}
            >
              <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.5} />
              {edition === "global"
                ? t("authCenter.workbuddy.openAppNamed", {
                    app: appName,
                    defaultValue: "打开 {{app}}",
                  })
                : t("authCenter.workbuddy.openApp")}
            </Button>
          </>
        }
      >
        {live?.running
          ? t("workbuddy.official.addAnotherRunning")
          : isSuccess && accounts.length === 0
            ? t("workbuddy.official.emptyBody")
            : t("workbuddy.official.addAnotherBody")}
      </Notice>
    </div>
  );
}
