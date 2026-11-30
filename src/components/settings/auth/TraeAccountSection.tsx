import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, Trash2, ArrowUpRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { toast } from "@/lib/toast";
import { traeApi } from "@/lib/api/trae";

interface TraeAccountSectionProps {
  helpSide?: "top" | "bottom";
}

const QUERY_KEY = "trae-accounts";

/**
 * 授权中心的 Trae 账号组（API Key 模式）。
 *
 * Trae 的登录凭据机制尚未在本机核实，这里先管理 CC Switch 自己维护的命名
 * API Key 账号（端点 + Key），存 `~/.cc-switch/trae_accounts.json`。
 * 「切换」= 把该账号写进 `~/.trae/models.json` 里同 id 的供应商条目。
 * 将来确认 Trae 有自己的登录时，可在同一卡片里加「从桌面端导入」入口。
 */
export function TraeAccountSection({
  helpSide: _helpSide,
}: TraeAccountSectionProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();

  const { data: accounts, isPending, isError, refetch } = useQuery({
    queryKey: [QUERY_KEY],
    queryFn: traeApi.list,
  });

  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [apiKey, setApiKey] = useState("");

  const upsert = useMutation({
    mutationFn: traeApi.upsert,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: [QUERY_KEY] });
      setAdding(false);
      setName("");
      setUrl("");
      setApiKey("");
    },
    onError: (error) => toast.error(String(error)),
  });

  const remove = useMutation({
    mutationFn: (accountId: string) => traeApi.remove(accountId),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: [QUERY_KEY] }),
    onError: (error) => toast.error(String(error)),
  });

  const switchAccount = useMutation({
    mutationFn: (accountId: string) => traeApi.switchAccount(accountId),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: [QUERY_KEY] });
      toast.success(t("trae.account.switched"));
    },
    onError: (error) => toast.error(String(error)),
  });

  const rows = useMemo(
    () => (accounts ?? [])
      .map((account) => ({ account, key: account.id }))
      .sort(
        (a, b) =>
          Number(b.account.isDefault) - Number(a.account.isDefault) ||
          a.account.name.localeCompare(b.account.name),
      ),
    [accounts],
  );

  const readyToAdd = Boolean(name.trim() && url.trim() && apiKey.trim());

  return (
    <div className="space-y-3">
      {isError && (
        <p className="text-xs text-destructive">{t("trae.account.loadFailed")}</p>
      )}
      <div className="space-y-2">
        {rows.map(({ account }) => (
          <div
            key={account.id}
            className="flex items-center justify-between gap-2 rounded-lg border border-border bg-surface px-3 py-2"
          >
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2 text-sm font-medium">
                <span className="truncate">{account.name}</span>
                {account.isDefault && (
                  <span className="rounded bg-subtle px-1.5 py-0.5 text-[10px] text-fg-2">
                    {t("trae.account.current")}
                  </span>
                )}
              </div>
              <div className="truncate text-xs text-fg-2">
                {account.url} · {account.keyTail}
              </div>
            </div>
            <div className="flex items-center gap-1">
              {!account.isDefault && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => switchAccount.mutate(account.id)}
                  disabled={switchAccount.isPending}
                  className="h-7 gap-1 text-xs"
                >
                  <ArrowUpRight className="h-3.5 w-3.5" />
                  {t("trae.account.switch")}
                </Button>
              )}
              <Button
                type="button"
                variant="ghost"
                size="icon"
                onClick={() => remove.mutate(account.id)}
                disabled={remove.isPending}
                aria-label={t("trae.account.remove")}
                className="h-7 w-7 text-fg-2"
              >
                <Trash2 className="h-3.5 w-3.5" />
              </Button>
            </div>
          </div>
        ))}
        {rows.length === 0 && !isPending && (
          <p className="text-xs text-fg-2">{t("trae.account.empty")}</p>
        )}
      </div>

      <div className="flex items-center justify-between">
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => setAdding((open) => !open)}
          className="h-7 gap-1"
        >
          <Plus className="h-3.5 w-3.5" />
          {t("trae.account.add")}
        </Button>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          onClick={() => refetch()}
          className="h-7 text-xs"
        >
          {t("common.refresh")}
        </Button>
      </div>

      {adding && (
        <div className="space-y-2 rounded-lg border border-border bg-surface p-3">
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
                  accountId: url.replace(/^https?:\/\/(www\.)?/, "").split("/")[0] ?? "",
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
      )}
    </div>
  );
}

