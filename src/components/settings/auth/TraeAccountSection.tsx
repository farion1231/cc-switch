import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { toast } from "@/lib/toast";
import { traeApi } from "@/lib/api/trae";
import {
  ManagedAccountsGroup,
  type GroupAccountRow,
  type GroupLoginFlow,
} from "@/components/settings/auth/ManagedAccountsGroup";

interface TraeAccountSectionProps {
  helpSide?: "top" | "bottom";
}

const QUERY_KEY = "trae-accounts";

/** API-Key 账号没有登录流程；给统一的账号卡片一个空闲态。 */
const IDLE_LOGIN: GroupLoginFlow = {
  starting: false,
  polling: false,
  pollingState: "idle",
  deviceCode: null,
  error: null,
  onCancel: () => {},
  onRetry: () => {},
};

/**
 * 授权中心的 Trae 账号组（API Key 模式）。
 *
 * Trae 的登录凭据机制尚未在本机核实，这里先管理 CC Switch 自己维护的命名
 * API Key 账号（端点 + Key），存 `~/.cc-switch/trae_accounts.json`。
 * 「切换」= 把该账号写进 `~/.trae/models.json` 里同 id 的供应商条目。
 * 将来确认 Trae 有自己的登录时，可在同一卡片里加「从桌面端导入」入口。
 */
export function TraeAccountSection({ helpSide }: TraeAccountSectionProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();

  const {
    data: accounts,
    isPending,
    isError,
    refetch,
  } = useQuery({
    queryKey: [QUERY_KEY],
    queryFn: traeApi.list,
  });

  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [apiKey, setApiKey] = useState("");

  const invalidateAccounts = () =>
    queryClient.invalidateQueries({ queryKey: [QUERY_KEY] });
  const invalidateProviders = () =>
    queryClient.invalidateQueries({ queryKey: ["providers", "trae"] });

  const upsert = useMutation({
    mutationFn: (payload: Parameters<typeof traeApi.upsert>[0]) =>
      traeApi.upsert(payload),
    onSuccess: () => {
      void invalidateAccounts();
      setAdding(false);
      setName("");
      setUrl("");
      setApiKey("");
    },
    onError: (error) => toast.error(String(error)),
  });

  const remove = useMutation({
    mutationFn: (accountId: string) => traeApi.remove(accountId),
    onSuccess: () => {
      void invalidateAccounts();
      void invalidateProviders();
    },
    onError: (error) => toast.error(String(error)),
  });

  const switchAccount = useMutation({
    mutationFn: (accountId: string) => traeApi.switchAccount(accountId),
    onSuccess: () => {
      void invalidateAccounts();
      void invalidateProviders();
      toast.success(t("trae.account.switched"));
    },
    onError: (error) => toast.error(String(error)),
  });

  const rows = useMemo<GroupAccountRow[]>(
    () =>
      (accounts ?? [])
        .slice()
        .sort(
          (a, b) =>
            Number(b.isDefault) - Number(a.isDefault) ||
            a.name.localeCompare(b.name),
        )
        .map((account) => ({
          id: account.id,
          login: account.name,
          details: [account.url, account.keyTail],
          isDefault: account.isDefault,
          needsReauth: false,
          users: [],
        })),
    [accounts],
  );

  const readyToAdd = Boolean(name.trim() && url.trim() && apiKey.trim());
  // 账号 id 也写进 models.json 当模型条目 id，用接口域名（同主机默认只留一个）
  const accountId = (() => {
    try {
      return new URL(url.trim()).host || name.trim();
    } catch {
      return name.trim();
    }
  })();

  const chooser = adding ? (
    <div className="space-y-2 border-t border-border px-3 py-3">
      <div className="grid gap-2 sm:grid-cols-2">
        <div className="space-y-1">
          <Label htmlFor="trae-account-name">{t("trae.account.name")}</Label>
          <Input
            id="trae-account-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="DeepSeek"
            autoComplete="off"
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="trae-account-url">{t("trae.account.url")}</Label>
          <Input
            id="trae-account-url"
            value={url}
            onChange={(event) => setUrl(event.target.value)}
            placeholder="https://api.example.com/v1/chat/completions"
            autoComplete="off"
          />
        </div>
      </div>
      <div className="space-y-1">
        <Label htmlFor="trae-account-key">{t("trae.account.key")}</Label>
        <Input
          id="trae-account-key"
          type="password"
          value={apiKey}
          onChange={(event) => setApiKey(event.target.value)}
          autoComplete="off"
        />
      </div>
      <div className="flex justify-end gap-2">
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => setAdding(false)}
        >
          {t("common.cancel")}
        </Button>
        <Button
          type="button"
          size="sm"
          disabled={!readyToAdd || upsert.isPending}
          onClick={() =>
            upsert.mutate({
              accountId: accountId,
              name: name.trim(),
              url: url.trim(),
              apiKey: apiKey.trim(),
            })
          }
        >
          {t("common.save")}
        </Button>
      </div>
    </div>
  ) : undefined;

  return (
    <ManagedAccountsGroup
      slug="trae"
      name={t("trae.account.title")}
      iconName="trae"
      help={t("trae.account.help")}
      helpSide={helpSide}
      accounts={rows}
      status={isError ? "error" : isPending ? "loading" : "ready"}
      statusErrorText={t("trae.account.loadFailed")}
      onRetryStatus={() => void refetch()}
      emptyText={t("trae.account.empty")}
      onAdd={() => setAdding((open) => !open)}
      chooser={chooser}
      defaultLabel={t("trae.account.current")}
      setDefaultLabel={t("trae.account.switch")}
      canReauth={false}
      onReauth={() => {}}
      onSetDefault={(id) => switchAccount.mutate(id)}
      settingDefault={switchAccount.isPending}
      onRemove={(id) => remove.mutate(id)}
      removing={remove.isPending}
      login={IDLE_LOGIN}
    />
  );
}
