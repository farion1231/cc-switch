import { Badge } from "@/components/ui/badge";
import { HoverTip } from "@/components/ui/hover-tip";
import { SearchField } from "@/components/ui/search-field";
import { useState, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, Plus, Search, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Switch } from "@/components/ui/switch";
import { isPlainObject } from "@/lib/requestOverrides";
import {
  dshCatalogDefaults,
  dshEffortEntry,
} from "@/config/dshProviderPresets";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { toast } from "@/lib/toast";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import {
  ReasoningEffortsField,
  ModelColumnLabels,
  ModelCompatibility,
} from "./OpenCodeFormFields";
import { TokenLimitInput, FieldError, fieldErrorProps } from "./shared";

export interface DshModel {
  id: string;
  name?: string;
  contextWindow?: number;
  maxTokens?: number;
  input?: ("text" | "image")[];
  compat?: Record<string, unknown>;
  reasoningEfforts?: false | Record<string, string | null>;
}

// An unquoted YAML off key can arrive as "false". Prefer an explicit off, including null.
function editableEfforts(efforts: DshModel["reasoningEfforts"]) {
  if (!efforts || !("false" in efforts)) return efforts;
  const { false: alias, ...rest } = efforts;
  return { off: alias, ...rest };
}

// Only send an explicitly entered key to a known API, never to the editable website.
const endpoints = new Map([
  ["anthropic", "https://api.anthropic.com/v1"],
  ["openai", "https://api.openai.com/v1"],
  ["deepseek", "https://api.deepseek.com/v1"],
  ["openrouter", "https://openrouter.ai/api/v1"],
  ["opencode", "https://opencode.ai/zen/v1"],
  ["opencode-go", "https://opencode.ai/inference/go/openai/v1"],
]);

const pageSize = 24;
const emptyModels: FetchedModel[] = [];
export function DshModelEditor({
  provider,
  inherited,
  models,
  onChange,
  errorFor,
  apiKey,
  proxyUrl,
}: {
  provider: string;
  inherited: boolean;
  models: DshModel[];
  onChange: (models: DshModel[]) => void;
  errorFor: (field: string) => string | undefined;
  apiKey: string;
  proxyUrl?: string;
}) {
  const { t } = useTranslation();
  const [query, setQuery] = useState<string>();
  const searchButton = useRef<HTMLButtonElement>(null);
  const filterLabel = t("dsh.catalog.filterConfigured");
  const [editing, setEditing] = useState<number>();
  // Keep disabled mappings in this editor only, never in the serialized profile.
  const drafts = useRef(new WeakMap<DshModel, DshModel["reasoningEfforts"]>());
  const [visible, setVisible] = useState(pageSize);
  const [expanded, setExpanded] = useState<number>();
  const [remote, setRemote] = useState<FetchedModel[]>();
  const [fetching, setFetching] = useState(false);
  const generation = useRef(0);
  useEffect(() => {
    setRemote(undefined);
    setFetching(false);
    return () => {
      generation.current++;
    };
  }, [apiKey, proxyUrl]);
  const endpoint = apiKey.trim() && endpoints.get(provider);
  const fetchList = async () => {
    if (!endpoint) return;
    const request = ++generation.current;
    setFetching(true);
    try {
      const result = await fetchModelsForConfig(
        endpoint,
        apiKey.trim(),
        undefined,
        undefined,
        undefined,
        {
          proxyUrl,
          apiFormat:
            provider === "anthropic" ? "anthropic-messages" : undefined,
        },
      );
      if (request !== generation.current) return;
      if (result.length) setRemote(result);
      else {
        setRemote(undefined);
        toast.info(t("providerForm.fetchModelsEmpty"));
      }
    } catch (err) {
      if (request === generation.current) {
        setRemote(undefined);
        showFetchModelsError(err, t);
      }
    } finally {
      if (request === generation.current) setFetching(false);
    }
  };
  const defaults = dshCatalogDefaults(provider)?.models ?? [];
  const hints = new Map(defaults.map((row) => [row[0], row]));

  function filter(value?: string) {
    setQuery(value);
    setVisible(pageSize);
    setEditing(undefined);
  }
  const needle = query?.trim().toLowerCase();
  const filtered = models
    .map((model, index) => ({ model, index }))
    .filter(
      ({ model, index }) =>
        !needle ||
        editing === index ||
        errorFor("dsh-model-" + index) ||
        [model.id, model.name, hints.get(model.id.trim())?.[1]].some((value) =>
          value?.toLowerCase().includes(needle),
        ),
    );
  // A validation error can reveal a later row. Keep it mounted while the user fixes it.
  const rendered = filtered.filter(
    ({ index }, rank) =>
      rank < visible || editing === index || errorFor("dsh-model-" + index),
  );
  const remaining = filtered.length - rendered.length;
  function replace(next: DshModel[]) {
    setExpanded(undefined);
    setEditing(undefined);
    if (next.length <= pageSize) setQuery(undefined);
    onChange(next);
  }
  const apply = ({ add, remove }: FetchedModelSelection) => {
    const removed = new Set(remove);
    replace([
      ...models.filter((m) => !removed.has(m.id.trim())),
      ...add.map((id) => ({ id })),
    ]);
  };
  return (
    <section className="space-y-3 border-l border-border pl-3">
      <div className="flex flex-wrap items-center gap-1">
        <Label>{t("opencode.models")}</Label>
        <Badge variant="outline" className="mr-auto font-normal text-fg-2">
          {t(
            inherited
              ? "providerPreset.group.dshCatalog"
              : "presetSelector.custom",
          )}
        </Badge>
        {models.length > pageSize && (
          <HoverTip content={filterLabel}>
            <Button
              ref={searchButton}
              type="button"
              variant="quiet"
              size="icon-compact"
              aria-label={filterLabel}
              aria-expanded={query !== undefined}
              onClick={() => filter(query === undefined ? "" : undefined)}
            >
              <Search className="h-4 w-4" />
            </Button>
          </HoverTip>
        )}
        {(defaults.length > 0 || endpoint) && (
          <FetchedModelPicker
            models={remote ?? emptyModels}
            catalogModels={defaults.map(([id, name]) => ({
              id,
              ownedBy: name,
            }))}
            configuredModelIds={models.map((m) => m.id)}
            description={t("dsh.catalog.modelHint")}
            onApply={apply}
            isFetching={fetching}
            onFetch={endpoint ? fetchList : undefined}
          />
        )}
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="h-7 gap-1"
          onClick={() => {
            filter();
            replace([{ id: "" }, ...models]);
            requestAnimationFrame(() => {
              document.getElementById("dsh-model-0")?.focus();
            });
          }}
        >
          <Plus className="h-3.5 w-3.5" />
          {t("opencode.addModel")}
        </Button>
      </div>
      {models.length > 0 && (
        <div className="space-y-2">
          {query !== undefined && (
            <SearchField
              autoFocus
              value={query}
              onValueChange={filter}
              clearLabel={t("common.clear")}
              placeholder={filterLabel}
              aria-label={filterLabel}
              onKeyDownCapture={(event) => {
                if (event.key === "Escape" && !event.nativeEvent.isComposing) {
                  event.preventDefault();
                  event.stopPropagation();
                  filter();
                  searchButton.current?.focus();
                }
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter") event.preventDefault();
              }}
            />
          )}
          {filtered.length ? (
            <ModelColumnLabels />
          ) : (
            <p className="text-sm text-fg-2">
              {t("providerForm.searchModelEmpty")}
            </p>
          )}
          {rendered.map(({ model, index }) => {
            const field = "dsh-model-" + index;
            const error = errorFor(field);
            const hint = hints.get(model.id.trim());
            const open = expanded === index;
            const update = (patch: Partial<DshModel>) => {
              const next = models.slice();
              next[index] = { ...model, ...patch };
              if (
                model.id === next[index].id &&
                next[index].reasoningEfforts === false
              )
                drafts.current.set(
                  next[index],
                  model.reasoningEfforts || drafts.current.get(model),
                );
              setEditing(index);
              onChange(next);
            };
            const inputs: NonNullable<DshModel["input"]> =
              model.input ?? (hint?.[3] ? ["text", "image"] : ["text"]);
            const levels = hint?.[4] ?? [];
            const efforts =
              editableEfforts(model.reasoningEfforts) ??
              (levels.length > 0 &&
                Object.fromEntries(levels.map(dshEffortEntry)));
            return (
              <div key={index} className="space-y-2">
                <div className="flex items-start gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-9 w-9 shrink-0"
                    aria-expanded={open}
                    aria-label={
                      t("opencode.toggleModelDetails") + " " + model.id
                    }
                    onClick={() => setExpanded(open ? undefined : index)}
                  >
                    <ChevronRight
                      className={open ? "h-4 w-4 rotate-90" : "h-4 w-4"}
                    />
                  </Button>
                  <ImeSafeInput
                    id={field}
                    aria-label={t("opencode.modelId")}
                    placeholder={t("opencode.modelId")}
                    className="min-w-0 flex-1"
                    title={model.id}
                    value={model.id}
                    onValueChange={(id) => update({ id })}
                    {...fieldErrorProps(field, error)}
                  />
                  <ImeSafeInput
                    className="min-w-0 flex-1"
                    aria-label={t("opencode.modelName")}
                    title={model.name || hint?.[1]}
                    placeholder={hint?.[1] || t("opencode.modelName")}
                    value={model.name ?? ""}
                    onValueChange={(name) =>
                      update({ name: name || undefined })
                    }
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-9 w-9 shrink-0 text-fg-2 hover:text-destructive"
                    aria-label={t("common.delete") + " " + model.id}
                    onClick={() =>
                      replace(models.filter((_, i) => i !== index))
                    }
                  >
                    <Trash2 className="h-4 w-4" />
                  </Button>
                </div>
                <FieldError field={field} message={error} />
                {open && (
                  <div className="ml-9 grid gap-3 border-l-2 border-muted pl-4 sm:grid-cols-2">
                    <div className="flex min-h-9 flex-wrap items-center gap-x-8 gap-y-2 sm:col-span-2">
                      <div className="flex items-center gap-2.5">
                        <Label
                          className="cursor-pointer"
                          htmlFor={field + "reasoning"}
                        >
                          {t("pi.form.reasoning")}
                        </Label>
                        <Switch
                          id={field + "reasoning"}
                          checked={!!efforts}
                          onCheckedChange={(checked) =>
                            update({
                              reasoningEfforts: checked
                                ? (drafts.current.get(model) ??
                                  (levels.length
                                    ? undefined
                                    : {
                                        low: "low",
                                        medium: "medium",
                                        high: "high",
                                      }))
                                : false,
                            })
                          }
                        />
                      </div>
                      <div className="flex items-center gap-2.5">
                        <Label
                          className="cursor-pointer"
                          htmlFor={field + "image"}
                        >
                          {t("pi.form.imageInput")}
                        </Label>
                        <Switch
                          id={field + "image"}
                          checked={inputs.includes("image")}
                          onCheckedChange={(checked) =>
                            update({
                              input:
                                hint && checked === hint[3]
                                  ? undefined
                                  : checked
                                    ? ["text", "image"]
                                    : ["text"],
                            })
                          }
                        />
                      </div>
                    </div>
                    {(["contextWindow", "maxTokens"] as const).map((key) => (
                      <div className="space-y-2" key={key}>
                        <Label htmlFor={field + key}>
                          {t(
                            key === "contextWindow"
                              ? "providerForm.tokenLimits.contextWindow"
                              : "providerForm.tokenLimits.maxOutputTokens",
                          )}
                        </Label>
                        <TokenLimitInput
                          id={field + key}
                          kind={key === "contextWindow" ? "context" : "output"}
                          placeholder={
                            key === "contextWindow"
                              ? hint?.[2].toString()
                              : undefined
                          }
                          value={model[key]}
                          onChange={(value) => {
                            if (Number.isSafeInteger(Number(value)))
                              update({
                                [key]: value ? Number(value) : undefined,
                              });
                          }}
                        />
                      </div>
                    ))}
                    {efforts && (
                      <ReasoningEffortsField
                        modelKey={field}
                        efforts={efforts}
                        editableValues
                        onChange={(reasoningEfforts) => {
                          // A re-enabled tier may use a provider-specific value (e.g. off → "none").
                          for (const level of levels) {
                            const [key, value] = dshEffortEntry(level);
                            if (!(key in efforts) && key in reasoningEfforts)
                              reasoningEfforts[key] = value;
                          }
                          update({ reasoningEfforts });
                        }}
                      />
                    )}
                    {(model.compat === undefined ||
                      isPlainObject(model.compat)) && (
                      <ModelCompatibility
                        modelKey={field}
                        options={model.compat}
                        onOptionsChange={(compat) =>
                          update({
                            compat: Object.keys(compat).length
                              ? compat
                              : undefined,
                          })
                        }
                      />
                    )}
                  </div>
                )}
              </div>
            );
          })}
          {remaining > 0 && (
            <Button
              type="button"
              variant="quiet"
              className="w-full"
              onClick={() => setVisible((current) => current + pageSize)}
            >
              {t("dsh.catalog.more")} ({remaining})
            </Button>
          )}
        </div>
      )}
      <p className="text-xs text-fg-2" role="status">
        {models.length
          ? t("dsh.catalog.defaultHint")
          : t("dsh.catalog.emptyModels")}
      </p>
    </section>
  );
}
