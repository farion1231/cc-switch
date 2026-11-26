import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useGatewayAccountMutations } from "@/lib/query/gateway";
import type {
  GatewayAccount,
  GatewayCredentialKind,
  GatewayProvider,
} from "@/types/gateway";

interface Props {
  accounts: GatewayAccount[];
  providers: GatewayProvider[];
  loading: boolean;
  onError: (reason: unknown) => void;
}

const KINDS: GatewayCredentialKind[] = [
  "api_key",
  "claude_oauth",
  "codex_oauth",
  "copilot",
  "xai_oauth",
];

export function GatewayAccountPanel({
  accounts,
  providers,
  loading,
  onError,
}: Props) {
  const { t } = useTranslation();
  const mutations = useGatewayAccountMutations();
  const [adding, setAdding] = useState(false);
  const [providerId, setProviderId] = useState(providers[0]?.id ?? "");
  const [label, setLabel] = useState("");
  const [kind, setKind] = useState<GatewayCredentialKind>("api_key");
  const [apiKey, setApiKey] = useState("");

  const providerName = (id: string) =>
    providers.find((provider) => provider.id === id)?.name ?? id;

  const create = async () => {
    try {
      const now = Math.floor(Date.now() / 1000);
      const id = crypto.randomUUID();
      await mutations.upsert.mutateAsync({
        id,
        providerId,
        label: label.trim(),
        kind,
        credentialKey: `credential-${id}`,
        authProvider: kind === "api_key" ? null : kind,
        managedAccountId: null,
        enabled: true,
        weight: 1,
        draining: false,
        sourceKind: null,
        sourceRef: null,
        sourceFingerprint: null,
        createdAt: now,
        updatedAt: now,
      });
      if (kind === "api_key" && apiKey.trim()) {
        await mutations.setSecret.mutateAsync({
          accountId: id,
          apiKey: apiKey.trim(),
        });
      }
      setAdding(false);
      setLabel("");
      setApiKey("");
    } catch (error) {
      onError(error);
    }
  };

  return (
    <div className="space-y-3">
      <div className="flex justify-end">
        <Button
          size="compact"
          variant="neutral"
          disabled={providers.length === 0}
          onClick={() => setAdding((value) => !value)}
        >
          <Plus className="h-3.5 w-3.5" />
          {t("gateway.addAccount", { defaultValue: "新增账号" })}
        </Button>
      </div>
      {adding && (
        <div className="space-y-3 rounded-card border border-border bg-surface p-4">
          <div className="grid gap-3 md:grid-cols-4">
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.provider", { defaultValue: "供应商" })}</span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={providerId}
                onChange={(e) => setProviderId(e.target.value)}
              >
                {providers.map((provider) => (
                  <option key={provider.id} value={provider.id}>
                    {provider.name}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.accountLabel", { defaultValue: "账号名" })}
              </span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={label}
                onChange={(e) => setLabel(e.target.value)}
              />
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>
                {t("gateway.credentialKind", { defaultValue: "凭据类型" })}
              </span>
              <select
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                value={kind}
                onChange={(e) =>
                  setKind(e.target.value as GatewayCredentialKind)
                }
              >
                {KINDS.map((value) => (
                  <option key={value} value={value}>
                    {value}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-caption text-fg-2">
              <span>{t("gateway.apiKey", { defaultValue: "API Key" })}</span>
              <input
                className="h-control w-full rounded-control border border-border-strong bg-app px-2 text-body text-fg-1"
                type="password"
                value={apiKey}
                disabled={kind !== "api_key"}
                onChange={(e) => setApiKey(e.target.value)}
                placeholder={
                  kind === "api_key"
                    ? "sk-…"
                    : t("gateway.managedHint", {
                        defaultValue: "由授权中心提供",
                      })
                }
              />
            </label>
          </div>
          <div className="flex justify-end gap-2">
            <Button
              size="compact"
              variant="quiet"
              onClick={() => setAdding(false)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              size="compact"
              variant="solid"
              disabled={!label.trim() || !providerId}
              onClick={() => void create()}
            >
              {t("common.save")}
            </Button>
          </div>
        </div>
      )}
      {loading ? (
        <div className="text-body text-fg-2">{t("common.loading")}</div>
      ) : accounts.length === 0 ? (
        <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-body text-fg-2">
          {t("gateway.emptyAccounts", { defaultValue: "还没有网关账号。" })}
        </div>
      ) : (
        <div className="overflow-hidden rounded-card border border-border">
          {accounts.map((account) => (
            <div
              key={account.id}
              className="flex flex-wrap items-center gap-3 border-b border-border bg-surface px-4 py-3 last:border-b-0"
            >
              <div className="min-w-48 flex-1">
                <div className="text-body font-medium text-fg-1">
                  {account.label}
                </div>
                <div className="text-caption text-fg-3">
                  {providerName(account.providerId)} · {account.kind}
                </div>
              </div>
              <div className="text-caption text-fg-2">
                {account.enabled
                  ? t("gateway.enabled", { defaultValue: "启用" })
                  : t("gateway.disabled", { defaultValue: "停用" })}
                {account.draining
                  ? ` · ${t("gateway.draining", { defaultValue: "排空" })}`
                  : ""}
              </div>
              <Button
                size="icon-compact"
                variant="quiet"
                aria-label={t("common.delete")}
                onClick={() =>
                  void mutations.remove.mutateAsync(account.id).catch(onError)
                }
              >
                <Trash2 className="h-3.5 w-3.5" />
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
