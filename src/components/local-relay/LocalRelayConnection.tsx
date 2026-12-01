import { useTranslation } from "react-i18next";
import { Copy } from "lucide-react";
import type { LocalRelayConfig } from "@/types";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { generateLocalRelayKey } from "@/lib/api/localRelay";
import {
  relayProtocols,
  relaySelectClass,
  type RelayAction,
} from "./LocalRelayModels";

type Props = {
  id: string;
  value: LocalRelayConfig;
  onChange: (value: LocalRelayConfig) => void;
  run: RelayAction;
  report: (message: string, failed?: boolean) => void;
};
export function LocalRelayUpstream({
  id,
  value,
  onChange,
}: Pick<Props, "id" | "value" | "onChange">) {
  const { t } = useTranslation();
  const patch = (updates: Partial<LocalRelayConfig>) =>
    onChange({ ...value, ...updates });
  return (
    <>
      <div className="space-y-2">
        <Label htmlFor={`${id}-key`}>{t("localRelay.sharedKey")}</Label>
        <Input
          id={`${id}-key`}
          type="password"
          autoComplete="off"
          value={value.apiKey}
          onChange={(e) => patch({ apiKey: e.target.value })}
          placeholder={t("localRelay.sharedKeyPlaceholder")}
        />
      </div>
      {relayProtocols.map((protocol) => (
        <div key={protocol.id} className="space-y-2">
          <Label htmlFor={`${id}-${protocol.id}`}>
            {protocol.label} Base URL
          </Label>
          <Input
            id={`${id}-${protocol.id}`}
            value={value[protocol.url]}
            onChange={(e) => patch({ [protocol.url]: e.target.value })}
            placeholder="https://api.example.com/v1"
          />
          <details className="text-xs text-muted-foreground">
            <summary className="cursor-pointer">
              {t("localRelay.overrideKey")}
            </summary>
            <Input
              className="mt-2"
              type="password"
              autoComplete="off"
              aria-label={`${protocol.label} API Key`}
              value={value[protocol.key]}
              onChange={(e) => patch({ [protocol.key]: e.target.value })}
              placeholder={t("localRelay.fallbackKey")}
            />
          </details>
        </div>
      ))}
    </>
  );
}
export function LocalRelayIdentity({
  id,
  value,
  onChange,
  run,
  report,
}: Props) {
  const { t } = useTranslation();
  const patch = (updates: Partial<LocalRelayConfig>) =>
    onChange({ ...value, ...updates });
  return (
    <div className="grid gap-3 sm:grid-cols-2">
      <div className="space-y-2">
        <Label htmlFor={`${id}-profile`}>{t("localRelay.profile")}</Label>
        <select
          id={`${id}-profile`}
          className={relaySelectClass}
          value={value.clientProfile}
          onChange={(e) =>
            patch({
              clientProfile: e.target
                .value as LocalRelayConfig["clientProfile"],
            })
          }
        >
          <option value="standard">{t("localRelay.standard")}</option>
          <option value="claude-desktop">Claude Desktop</option>
          <option value="claude-code">Claude Code</option>
          <option value="chatgpt">ChatGPT</option>
        </select>
        <p className="text-xs text-muted-foreground">
          {t("localRelay.profileHelp")}
        </p>
      </div>
      <div className="space-y-2">
        <Label htmlFor={`${id}-local-key`}>{t("localRelay.localKey")}</Label>
        <div className="flex gap-2">
          <Input
            id={`${id}-local-key`}
            type="password"
            autoComplete="off"
            minLength={value.enabled ? 16 : undefined}
            value={value.localKey}
            onChange={(e) => patch({ localKey: e.target.value })}
          />
          <Button
            type="button"
            variant="outline"
            size="icon"
            aria-label={t("localRelay.copyKey")}
            disabled={!value.localKey}
            onClick={() =>
              run(async () => {
                await navigator.clipboard.writeText(value.localKey);
                report(t("localRelay.copied"));
              })
            }
          >
            <Copy size={14} />
          </Button>
        </div>
        <button
          type="button"
          className="text-xs text-muted-foreground underline"
          onClick={() => patch({ localKey: generateLocalRelayKey() })}
        >
          {t("localRelay.regenerate")}
        </button>
      </div>
    </div>
  );
}
