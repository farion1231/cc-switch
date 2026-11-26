import { useTranslation } from "react-i18next";

interface Props {
  modelPolicy: string;
  accountPolicy: string;
  onModelPolicyChange: (value: string) => void;
  onAccountPolicyChange: (value: string) => void;
}

/** 两层策略编辑器：L1 只决定成员，L2 只决定当前成员的账号。 */
export function GatewayPolicyForm({
  modelPolicy,
  accountPolicy,
  onModelPolicyChange,
  onAccountPolicyChange,
}: Props) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-3 lg:grid-cols-2">
      <label className="space-y-1 text-caption text-fg-2">
        <span>
          L1 · {t("gateway.modelPolicy", { defaultValue: "模型层策略" })}
        </span>
        <textarea
          className="min-h-64 w-full rounded-control border border-border-strong bg-app p-2 font-mono text-caption text-fg-1"
          value={modelPolicy}
          onChange={(event) => onModelPolicyChange(event.target.value)}
        />
      </label>
      <label className="space-y-1 text-caption text-fg-2">
        <span>
          L2 · {t("gateway.accountPolicy", { defaultValue: "账号层策略" })}
        </span>
        <textarea
          className="min-h-64 w-full rounded-control border border-border-strong bg-app p-2 font-mono text-caption text-fg-1"
          value={accountPolicy}
          onChange={(event) => onAccountPolicyChange(event.target.value)}
        />
      </label>
    </div>
  );
}
