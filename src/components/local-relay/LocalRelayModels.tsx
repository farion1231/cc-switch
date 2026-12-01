import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Plus, RefreshCw } from "lucide-react";
import type { LocalRelayConfig, LocalRelayProtocol } from "@/types";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { localRelayApi } from "@/lib/api/localRelay";

export const relayProtocols = [
  {
    id: "chat",
    label: "GPT · Chat Completions",
    url: "chatBaseUrl",
    key: "chatApiKey",
  },
  {
    id: "responses",
    label: "GPT · Responses",
    url: "responsesBaseUrl",
    key: "responsesApiKey",
  },
  {
    id: "anthropic",
    label: "Claude · Messages",
    url: "anthropicBaseUrl",
    key: "anthropicApiKey",
  },
] as const;
export const relaySelectClass =
  "h-9 w-full rounded-md border border-input bg-background px-3 text-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";
export type RelayAction = (action: () => Promise<void>) => Promise<void>;

type Props = {
  value: LocalRelayConfig;
  onChange: (value: LocalRelayConfig) => void;
  run: RelayAction;
  report: (message: string, failed?: boolean) => void;
};

export function LocalRelayModels({ value, onChange, run, report }: Props) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [manualModel, setManualModel] = useState("");
  const [testModel, setTestModel] = useState("");
  const [testProtocol, setTestProtocol] = useState<LocalRelayProtocol>("chat");
  const patch = (updates: Partial<LocalRelayConfig>) =>
    onChange({ ...value, ...updates });
  const models = [
    ...new Set([...Object.keys(value.catalog), ...value.models]),
  ].sort();
  const shown = models.filter((model) =>
    model.toLowerCase().includes(query.toLowerCase()),
  );
  return (
    <div className="space-y-3 rounded-md border border-border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm font-medium">
          {t("localRelay.modelsSelected", { count: value.models.length })}
        </span>
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() =>
            run(async () => {
              if (!relayProtocols.some((p) => value[p.url].trim()))
                throw new Error(t("localRelay.baseRequired"));
              const result = await localRelayApi.discover(value);
              onChange({ ...value, catalog: result.catalog });
              const errors = Object.entries(result.errors).map(
                ([protocol, reason]) => `${protocol}: ${reason}`,
              );
              report(
                t("localRelay.discovered", {
                  count: Object.keys(result.catalog).length,
                }) + (errors.length ? "\n" + errors.join("\n") : ""),
                errors.length > 0,
              );
            })
          }
        >
          <RefreshCw className="mr-2 size-4" />
          {t("localRelay.discover")}
        </Button>
      </div>
      {models.length > 0 ? (
        <>
          <Input
            aria-label={t("localRelay.filter")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("localRelay.filter")}
          />
          <div className="flex gap-3 text-xs">
            <button
              type="button"
              className="text-primary underline"
              onClick={() =>
                patch({ models: [...new Set([...value.models, ...shown])] })
              }
            >
              {t("localRelay.selectShown")}
            </button>
            <button
              type="button"
              className="text-muted-foreground underline"
              onClick={() => patch({ models: [] })}
            >
              {t("localRelay.clear")}
            </button>
          </div>
          <div
            className="max-h-52 space-y-1 overflow-y-auto"
            aria-label={t("localRelay.modelList")}
          >
            {shown.map((model) => (
              <label
                key={model}
                className="flex items-center gap-2 rounded px-1 py-1.5 text-sm hover:bg-muted"
              >
                <Checkbox
                  checked={value.models.includes(model)}
                  onCheckedChange={(selected) =>
                    patch({
                      models: selected
                        ? [...value.models, model]
                        : value.models.filter((m) => m !== model),
                    })
                  }
                />
                <span className="min-w-0 flex-1 break-all">{model}</span>
                <span className="shrink-0 text-[10px] text-muted-foreground">
                  {value.catalog[model]?.join(" / ") ?? t("localRelay.manual")}
                </span>
              </label>
            ))}
          </div>
        </>
      ) : (
        <p className="text-xs text-muted-foreground">
          {t("localRelay.modelsEmpty")}
        </p>
      )}
      <div className="flex gap-2">
        <Input
          aria-label={t("localRelay.manualModel")}
          value={manualModel}
          onChange={(e) => setManualModel(e.target.value)}
          placeholder={t("localRelay.manualModel")}
        />
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!manualModel.trim()}
          onClick={() => {
            patch({
              models: [...new Set([...value.models, manualModel.trim()])],
            });
            setManualModel("");
          }}
        >
          <Plus className="mr-1 size-4" />
          {t("localRelay.add")}
        </Button>
      </div>
      {value.models.length > 0 && (
        <div className="grid items-end gap-2 sm:grid-cols-[1fr_1fr_auto]">
          <label className="space-y-1 text-xs">
            {t("localRelay.testModel")}
            <select
              className={relaySelectClass}
              aria-label={t("localRelay.testModel")}
              value={
                value.models.includes(testModel) ? testModel : value.models[0]
              }
              onChange={(e) => setTestModel(e.target.value)}
            >
              {value.models.map((m) => (
                <option key={m}>{m}</option>
              ))}
            </select>
          </label>
          <label className="space-y-1 text-xs">
            {t("localRelay.testProtocol")}
            <select
              className={relaySelectClass}
              aria-label={t("localRelay.testProtocol")}
              value={testProtocol}
              onChange={(e) =>
                setTestProtocol(e.target.value as LocalRelayProtocol)
              }
            >
              {relayProtocols.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.label}
                </option>
              ))}
            </select>
          </label>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() =>
              run(async () => {
                const result = await localRelayApi.probe(
                  value,
                  testProtocol,
                  value.models.includes(testModel)
                    ? testModel
                    : value.models[0],
                );
                report(
                  t("localRelay.probeResult", {
                    message: result.message,
                    status: result.status,
                  }),
                  !result.ok,
                );
              })
            }
          >
            {t("localRelay.probe")}
          </Button>
        </div>
      )}
    </div>
  );
}
