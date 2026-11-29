import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { GripVertical, Plus, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useGatewayCatalogMutations } from "@/lib/query/gateway";
import type {
  GatewayModel,
  GatewayOffering,
  GatewayProvider,
} from "@/types/gateway";
import { cn } from "@/lib/utils";

interface Props {
  models: GatewayModel[];
  offerings: GatewayOffering[];
  providers: GatewayProvider[];
  loading: boolean;
  onError: (reason: unknown) => void;
}

const PROVIDER_NAME_COLLATOR = new Intl.Collator("zh-Hans-CN-u-co-pinyin", {
  sensitivity: "base",
  numeric: true,
});
const MODEL_NAME_COLLATOR = new Intl.Collator("en", {
  sensitivity: "base",
  numeric: true,
});

function nowSeconds() {
  return Math.floor(Date.now() / 1000);
}

function modelSlug(value: string): string {
  return (
    value
      .trim()
      .toLowerCase()
      .replace(/[^a-z0-9._-]+/g, "-")
      .replace(/^-+|-+$/g, "") || "unified-model"
  );
}

function uniqueModel(displayName: string, clientId: string): GatewayModel {
  const now = nowSeconds();
  return {
    id: crypto.randomUUID(),
    clientId,
    displayName,
    family: null,
    contextWindow: null,
    maxOutputTokens: null,
    inputModalities: ["text"],
    reasoningLevels: [],
    defaultReasoningLevel: null,
    aliases: [],
    enabled: true,
    createdAt: now,
    updatedAt: now,
  };
}

function nextClientId(displayName: string, models: GatewayModel[]): string {
  const used = new Set(models.map((model) => model.clientId));
  let clientId = modelSlug(displayName);
  let suffix = 2;
  while (used.has(clientId)) clientId = `${modelSlug(displayName)}-${suffix++}`;
  return clientId;
}

/**
 * 模型映射台：按供应商列出上游模型，每一行右侧选择或输入它对应的标准模型名。
 * 标准名就是客户端可见的统一模型名；输入新名称会在保存时写入统一模型目录。
 */
export function GatewayModelPanel({
  models: sourceModels,
  offerings: sourceOfferings,
  providers,
  loading,
  onError,
}: Props) {
  const { t } = useTranslation();
  const mutations = useGatewayCatalogMutations();
  const [models, setModels] = useState<GatewayModel[]>([]);
  const [offerings, setOfferings] = useState<GatewayOffering[]>([]);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [search, setSearch] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [removedOfferingIds, setRemovedOfferingIds] = useState<Set<string>>(
    new Set(),
  );
  const initialized = useRef(false);

  useEffect(() => {
    if (loading || initialized.current) return;
    initialized.current = true;
    setModels(sourceModels.map((model) => ({ ...model })));
    setOfferings(sourceOfferings.map((offering) => ({ ...offering })));
    setDrafts(
      Object.fromEntries(
        sourceOfferings.map((offering) => {
          const model = sourceModels.find(
            (item) => item.id === offering.modelId,
          );
          return [offering.id, model?.displayName ?? ""];
        }),
      ),
    );
  }, [loading, sourceModels, sourceOfferings]);

  const providerNameById = useMemo(
    () => new Map(providers.map((provider) => [provider.id, provider.name])),
    [providers],
  );
  const providerName = (id: string) => providerNameById.get(id) ?? id;

  /** 完全相同（区分大小写）的标准模型只保留一条，名称按字符顺序排列。 */
  const standardModels = useMemo(() => {
    const byName = new Map<string, GatewayModel>();
    for (const model of models) {
      const name = model.displayName.trim();
      if (!name) continue;
      const current = byName.get(name);
      if (!current) byName.set(name, model);
    }
    return [...byName.values()].sort(
      (a, b) =>
        MODEL_NAME_COLLATOR.compare(a.displayName, b.displayName) ||
        a.displayName.localeCompare(b.displayName),
    );
  }, [models]);

  const standardNames = useMemo(
    () => standardModels.map((model) => model.displayName),
    [standardModels],
  );

  const filteredOfferings = useMemo(() => {
    const keyword = search.trim().toLocaleLowerCase();
    return offerings
      .filter((offering) => {
        if (!keyword) return true;
        return (
          providerName(offering.providerId)
            .toLocaleLowerCase()
            .includes(keyword) ||
          offering.upstreamModel.toLocaleLowerCase().includes(keyword) ||
          (drafts[offering.id] ?? "").toLocaleLowerCase().includes(keyword)
        );
      })
      .sort(
        (a, b) =>
          PROVIDER_NAME_COLLATOR.compare(
            providerName(a.providerId),
            providerName(b.providerId),
          ) || a.upstreamModel.localeCompare(b.upstreamModel),
      );
  }, [offerings, drafts, providerNameById, search]);

  const providerGroups = useMemo(() => {
    const groups = new Map<string, GatewayOffering[]>();
    for (const offering of filteredOfferings) {
      const list = groups.get(offering.providerId) ?? [];
      list.push(offering);
      groups.set(offering.providerId, list);
    }
    return [...groups.entries()].sort(([a], [b]) =>
      PROVIDER_NAME_COLLATOR.compare(providerName(a), providerName(b)),
    );
  }, [filteredOfferings, providerNameById]);

  const markDirty = () => {
    setDirty(true);
    setStatus(null);
  };

  const findStandard = (name: string) =>
    standardModels.find((model) => model.displayName.trim() === name.trim()) ??
    null;

  const ensureStandard = (rawName: string): GatewayModel | null => {
    const name = rawName.trim();
    if (!name) return null;
    const existing = findStandard(name);
    if (existing) return existing;
    const created = uniqueModel(name, nextClientId(name, models));
    setModels((current) => [...current, created]);
    return created;
  };

  const commitName = (offeringId: string, rawName: string) => {
    const name = rawName.trim();
    setDrafts((current) => ({ ...current, [offeringId]: name }));
    if (!name) {
      setOfferings((current) =>
        current.map((offering) =>
          offering.id === offeringId ? { ...offering, modelId: "" } : offering,
        ),
      );
      markDirty();
      return;
    }
    const standard = ensureStandard(name);
    if (!standard) return;
    setOfferings((current) =>
      current.map((offering) =>
        offering.id === offeringId
          ? { ...offering, modelId: standard.id }
          : offering,
      ),
    );
    setDrafts((current) => ({
      ...current,
      [offeringId]: standard.displayName,
    }));
    markDirty();
  };

  const addDraftStandard = () => {
    const base = t("gateway.mapping.untitledModel", {
      defaultValue: "新统一模型",
    });
    let index = standardModels.length + 1;
    let name = `${base} ${index}`;
    while (findStandard(name)) name = `${base} ${++index}`;
    ensureStandard(name);
    setDrafts((current) => ({ ...current }));
    markDirty();
    setStatus(
      t("gateway.mapping.newModelHint", {
        defaultValue: "已加入候选；在任意一行选择它并保存映射后才会保留。",
      }),
    );
  };

  const save = async () => {
    setSaving(true);
    try {
      setStatus(null);
      const workingModels = models.map((model) => ({ ...model }));
      const ensureWorking = (rawName: string) => {
        const name = rawName.trim();
        if (!name) return null;
        const found = workingModels.find(
          (model) => model.displayName.trim() === name,
        );
        if (found) return found;
        const created = uniqueModel(name, nextClientId(name, workingModels));
        workingModels.push(created);
        return created;
      };

      const savedOfferings = offerings.map((offering) => {
        const name = (drafts[offering.id] ?? "").trim();
        const model = ensureWorking(name);
        if (!model) {
          throw new Error(
            t("gateway.mapping.missingTarget", {
              defaultValue: "有供应商模型没有选择标准模型名。",
            }),
          );
        }
        return { ...offering, modelId: model.id };
      });

      const mappedIds = new Set(
        savedOfferings.map((offering) => offering.modelId),
      );
      const usedModels = workingModels.filter((model) =>
        mappedIds.has(model.id),
      );
      const unusedModels = workingModels.filter(
        (model) => !mappedIds.has(model.id),
      );

      const clientIds = new Set<string>();
      for (const model of usedModels) {
        const clientId = model.clientId.trim();
        if (!clientId) throw new Error(t("gateway.mapping.emptyClientId"));
        if (clientIds.has(clientId)) {
          throw new Error(
            t("gateway.mapping.duplicateClientId", { id: clientId }),
          );
        }
        clientIds.add(clientId);
      }

      const updatedAt = nowSeconds();
      for (const model of usedModels) {
        await mutations.upsertModel.mutateAsync({ ...model, updatedAt });
      }
      for (const offering of savedOfferings) {
        await mutations.upsertOffering.mutateAsync({ ...offering, updatedAt });
      }
      const persistedOfferingIds = new Set(
        sourceOfferings.map((offering) => offering.id),
      );
      for (const offeringId of removedOfferingIds) {
        if (persistedOfferingIds.has(offeringId)) {
          await mutations.removeOffering.mutateAsync(offeringId);
        }
      }
      const persistedModelIds = new Set(sourceModels.map((model) => model.id));
      for (const model of unusedModels) {
        if (persistedModelIds.has(model.id)) {
          await mutations.removeModel.mutateAsync(model.id);
        }
      }

      setModels(usedModels);
      setOfferings(savedOfferings);
      setDrafts(
        Object.fromEntries(
          savedOfferings.map((offering) => {
            const model = usedModels.find(
              (item) => item.id === offering.modelId,
            );
            return [offering.id, model?.displayName ?? ""];
          }),
        ),
      );
      setRemovedOfferingIds(new Set());
      setDirty(false);
      setStatus(t("gateway.mapping.saved"));
    } catch (error) {
      onError(error);
    } finally {
      setSaving(false);
    }
  };

  if (loading) {
    return <div className="text-body text-fg-2">{t("common.loading")}</div>;
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="text-title text-fg-1">{t("gateway.mapping.title")}</h2>
          <p className="mt-1 text-caption text-fg-3">
            {t("gateway.mapping.description")}
          </p>
        </div>
        <div className="flex items-center gap-2">
          <Button size="compact" variant="neutral" onClick={addDraftStandard}>
            <Plus className="h-3.5 w-3.5" />
            {t("gateway.mapping.newModel")}
          </Button>
          <Button
            size="compact"
            variant="solid"
            disabled={saving || !dirty}
            onClick={() => void save()}
          >
            {saving ? t("common.saving") : t("gateway.mapping.save")}
          </Button>
        </div>
      </div>

      {status && (
        <div
          role="status"
          aria-live="polite"
          className="rounded-control border border-border bg-subtle px-3 py-2 text-caption text-fg-2"
        >
          {status}
        </div>
      )}

      <section className="rounded-card border border-border bg-surface">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border p-3">
          <div>
            <h3 className="text-body font-semibold text-fg-1">
              {t("gateway.mapping.providerPool")}
            </h3>
            <p className="text-caption text-fg-3">
              {t("gateway.mapping.providerPoolHint")}
            </p>
          </div>
          <div className="relative w-full max-w-sm">
            <Search className="pointer-events-none absolute start-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-fg-3" />
            <Input
              aria-label={t("gateway.mapping.search")}
              className="h-control-sm ps-8 text-caption"
              placeholder={t("gateway.mapping.search")}
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </div>
        </div>
        <div className="max-h-[calc(100vh-20rem)] space-y-3 overflow-y-auto p-3">
          {providerGroups.length === 0 ? (
            <EmptyState>{t("gateway.mapping.emptyPool")}</EmptyState>
          ) : (
            providerGroups.map(([groupId, group]) => (
              <div key={groupId} className="space-y-1.5">
                <div className="px-0.5 text-caption font-medium text-fg-2">
                  {providerName(groupId)}
                </div>
                {group.map((offering) => (
                  <article
                    key={offering.id}
                    className="flex flex-wrap items-center gap-3 rounded-control border border-border bg-subtle/30 px-3 py-2.5"
                  >
                    <span
                      aria-hidden="true"
                      className="flex h-5 w-5 shrink-0 items-center justify-center text-fg-3"
                    >
                      <GripVertical className="h-3.5 w-3.5" />
                    </span>
                    <div className="min-w-56 flex-1">
                      <div className="truncate text-caption font-medium text-fg-1">
                        {offering.upstreamModel}
                      </div>
                      <div className="truncate text-caption text-fg-3">
                        {providerName(offering.providerId)}
                      </div>
                    </div>
                    <StandardNamePicker
                      value={drafts[offering.id] ?? ""}
                      options={standardNames}
                      onChange={(value) =>
                        setDrafts((current) => ({
                          ...current,
                          [offering.id]: value,
                        }))
                      }
                      onCommit={(value) => commitName(offering.id, value)}
                    />
                  </article>
                ))}
              </div>
            ))
          )}
        </div>
      </section>
    </div>
  );
}

function StandardNamePicker({
  value,
  options,
  onChange,
  onCommit,
}: {
  value: string;
  options: string[];
  onChange: (value: string) => void;
  onCommit: (value: string) => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  const id = useRef(`standard-${crypto.randomUUID()}`).current;
  const normalized = value.trim();
  const normalizedForSearch = normalized.toLocaleLowerCase();
  const exact = options.some((option) => option.trim() === normalized);
  const filtered =
    exact || !normalized
      ? options
      : options.filter((option) =>
          option.toLocaleLowerCase().includes(normalizedForSearch),
        );
  const canCreate = Boolean(value.trim()) && !exact;
  const rows = canCreate
    ? [...filtered, `__create__${value.trim()}`]
    : filtered;

  const commit = (next: string) => {
    const name = next.startsWith("__create__")
      ? next.slice("__create__".length)
      : next;
    onChange(name);
    onCommit(name);
    setOpen(false);
    setActiveIndex(-1);
  };

  return (
    <div className="relative w-64 shrink-0">
      <Input
        aria-label={t("gateway.mapping.standardName")}
        role="combobox"
        aria-expanded={open}
        aria-controls={`${id}-list`}
        aria-autocomplete="list"
        aria-activedescendant={
          activeIndex >= 0 ? `${id}-option-${activeIndex}` : undefined
        }
        className="h-control-sm text-caption"
        value={value}
        placeholder={t("gateway.mapping.standardPlaceholder")}
        onFocus={() => {
          setOpen(true);
          setActiveIndex(-1);
        }}
        onChange={(event) => {
          onChange(event.target.value);
          setOpen(true);
          setActiveIndex(-1);
        }}
        onBlur={() => {
          if (value.trim()) onCommit(value);
          setOpen(false);
        }}
        onKeyDown={(event) => {
          if (event.key === "ArrowDown") {
            event.preventDefault();
            setOpen(true);
            setActiveIndex((index) => Math.min(index + 1, rows.length - 1));
          } else if (event.key === "ArrowUp") {
            event.preventDefault();
            setOpen(true);
            setActiveIndex((index) => Math.max(index - 1, 0));
          } else if (event.key === "Enter") {
            event.preventDefault();
            if (activeIndex >= 0 && rows[activeIndex]) {
              commit(rows[activeIndex]);
            } else if (value.trim()) {
              commit(value);
            }
          } else if (event.key === "Escape") {
            setOpen(false);
            setActiveIndex(-1);
          }
        }}
      />
      {open && rows.length > 0 && (
        <div
          id={`${id}-list`}
          role="listbox"
          className="absolute z-20 mt-1 max-h-56 w-full overflow-y-auto rounded-control border border-border-strong bg-surface p-1 shadow-v7-md"
        >
          {rows.map((row, index) => {
            const create = row.startsWith("__create__");
            const name = create ? row.slice("__create__".length) : row;
            return (
              <button
                key={`${row}-${index}`}
                id={`${id}-option-${index}`}
                type="button"
                role="option"
                aria-selected={index === activeIndex}
                className={cn(
                  "flex w-full items-center rounded-control px-2 py-1.5 text-start text-caption",
                  index === activeIndex
                    ? "bg-subtle text-fg-1"
                    : "text-fg-2 hover:bg-subtle",
                )}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => commit(row)}
              >
                {create ? t("gateway.mapping.createOption", { name }) : name}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}

function EmptyState({ children }: { children: React.ReactNode }) {
  return (
    <div className="rounded-card border border-dashed border-border px-4 py-8 text-center text-caption text-fg-2">
      {children}
    </div>
  );
}
