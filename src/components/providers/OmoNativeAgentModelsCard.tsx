import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ChevronDown } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useProvidersQuery } from "@/lib/query/queries";
import { omoApi, omoNativeApi } from "@/lib/api/omo";
import { cn } from "@/lib/utils";

type AgentGroup = "research" | "plan" | "review";

export const OMO_NATIVE_AGENTS: Record<
  string,
  { name: string; zh: string; group: AgentGroup }
> = {
  explore: { name: "explore", zh: "代码库检索", group: "research" },
  librarian: { name: "librarian", zh: "文档与依赖研究", group: "research" },
  "plan-consultant": {
    name: "plan-consultant",
    zh: "规划顾问",
    group: "plan",
  },
  "plan-reviewer": { name: "plan-reviewer", zh: "规划评审", group: "plan" },
  "omo-native-code-reviewer": {
    name: "code-reviewer",
    zh: "代码评审",
    group: "review",
  },
  "omo-native-gate-reviewer": {
    name: "gate-reviewer",
    zh: "交付前把关",
    group: "review",
  },
  "omo-native-qa-executor": {
    name: "qa-executor",
    zh: "验收执行",
    group: "review",
  },
};

export const OMO_NATIVE_CATEGORIES: Record<string, string> = {
  architect: "架构设计",
  artistry: "创意实现",
  deep: "深度推理",
  quick: "快速任务",
  ultrabrain: "复杂逻辑",
  "unspecified-low": "通用（低）",
  "unspecified-high": "通用（高）",
  "visual-engineering": "视觉工程",
  writing: "写作",
};

const DEFAULT_VALUE = "__default__";
const AGENT_GROUPS: { key: AgentGroup; title: string }[] = [
  { key: "research", title: "研究 Research" },
  { key: "plan", title: "规划 Plan" },
  { key: "review", title: "评审与验收 Review" },
];

type Section = Record<string, unknown>;
type Draft = Record<string, string>;
type ModelOption = { value: string; label: string };

function modelOf(section: Section | undefined, key: string): string {
  const entry = section?.[key];
  if (!entry || typeof entry !== "object") return "";
  const model = (entry as Record<string, unknown>).model;
  return typeof model === "string" ? model : "";
}

function toDraft(section: Section | undefined, keys: string[]): Draft {
  return Object.fromEntries(keys.map((key) => [key, modelOf(section, key)]));
}

export function toSection(draft: Draft): Section {
  return Object.fromEntries(
    Object.entries(draft)
      .filter(([, model]) => model.trim().length > 0)
      .map(([key, model]) => [key, { model: model.trim() }]),
  );
}

/** 只从 OmO Native 自己的供应商取模型，别的应用的模型不出现在这里。 */
export function collectNativeModelOptions(
  providers: Record<string, { name?: string; settingsConfig?: unknown }>,
): ModelOption[] {
  return Object.entries(providers).flatMap(([providerId, provider]) => {
    const config = provider.settingsConfig;
    const models =
      config && typeof config === "object"
        ? (config as Record<string, unknown>).models
        : undefined;
    if (!Array.isArray(models)) return [];
    return models.flatMap((model) => {
      const id =
        typeof model === "string"
          ? model
          : model && typeof model === "object"
            ? (model as Record<string, unknown>).id
            : undefined;
      if (typeof id !== "string" || id.length === 0) return [];
      return [
        {
          value: `${providerId}/${id}`,
          label: `${provider.name || providerId} / ${id}`,
        },
      ];
    });
  });
}

function Row({
  label,
  hint,
  value,
  options,
  onChange,
}: {
  label: string;
  hint?: string;
  value: string;
  options: ModelOption[];
  onChange: (value: string) => void;
}) {
  const selected = value || DEFAULT_VALUE;
  return (
    <div className="flex items-center gap-4 border-t border-border/60 py-2.5 first:border-t-0">
      <div className="w-56 min-w-0 shrink-0">
        <div className="truncate text-body text-strong text-fg-1">{label}</div>
        {hint ? (
          <div className="truncate text-caption text-fg-2">{hint}</div>
        ) : null}
      </div>
      <div className="relative min-w-0 flex-1">
        <select
          aria-label={label}
          value={selected}
          onChange={(event) => {
            const next = event.target.value;
            onChange(next === DEFAULT_VALUE ? "" : next);
          }}
          style={{ WebkitAppearance: "none", appearance: "none" }}
          className="h-9 w-full truncate rounded-md border border-border bg-app px-3 pr-8 text-body text-fg-1 outline-none"
        >
          <option value={DEFAULT_VALUE}>（默认）</option>
          {value && !options.some((option) => option.value === value) ? (
            <option value={value}>{value}</option>
          ) : null}
          {options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </select>
        <ChevronDown className="pointer-events-none absolute right-2 top-1/2 h-4 w-4 -translate-y-1/2 text-fg-2" />
      </div>
    </div>
  );
}

function Group({
  title,
  count,
  children,
}: {
  title: string;
  count: number;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(true);
  return (
    <div className="rounded-lg border border-border">
      <button
        type="button"
        onClick={() => setOpen((current) => !current)}
        aria-expanded={open}
        className="flex w-full items-center gap-2 px-4 py-3 text-start"
      >
        <ChevronDown
          className={cn(
            "h-4 w-4 shrink-0 text-fg-2 transition-transform",
            !open && "-rotate-90",
          )}
        />
        <span className="text-body font-medium text-fg-1">{title}</span>
        <span className="rounded-full border border-border px-2 text-caption text-fg-2">
          {count}
        </span>
      </button>
      {open ? <div className="px-4 pb-2">{children}</div> : null}
    </div>
  );
}

export function OmoNativeAgentModelsCard() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: providersData } = useProvidersQuery("omo-native");
  const modelOptions = useMemo(
    () => collectNativeModelOptions(providersData?.providers ?? {}),
    [providersData],
  );
  const { data } = useQuery({
    queryKey: ["omo-native-agent-models"],
    queryFn: omoNativeApi.readAgentModels,
    staleTime: 30_000,
  });
  const [agents, setAgents] = useState<Draft>({});
  const [categories, setCategories] = useState<Draft>({});

  useEffect(() => {
    if (!data) return;
    setAgents(toDraft(data.agents, Object.keys(OMO_NATIVE_AGENTS)));
    setCategories(toDraft(data.categories, Object.keys(OMO_NATIVE_CATEGORIES)));
  }, [data]);

  const save = useMutation({
    mutationFn: () =>
      omoNativeApi.writeAgentModels(toSection(agents), toSection(categories)),
    onSuccess: (saved) => {
      queryClient.setQueryData(["omo-native-agent-models"], saved);
      toast.success(t("omo.globalConfigSaved"));
    },
    onError: (error) => toast.error(String(error)),
  });

  const copy = useMutation({
    mutationFn: async () => {
      const local = await omoApi.readLocalFile();
      const sourceAgents = local.agents as Section | undefined;
      const sourceCategories = local.categories as Section | undefined;
      const nextAgents = { ...agents };
      const nextCategories = { ...categories };
      let agentCount = 0;
      let categoryCount = 0;
      for (const key of Object.keys(OMO_NATIVE_AGENTS)) {
        const model = modelOf(sourceAgents, key);
        if (model) {
          nextAgents[key] = model;
          agentCount += 1;
        }
      }
      for (const key of Object.keys(OMO_NATIVE_CATEGORIES)) {
        const model = modelOf(sourceCategories, key);
        if (model) {
          nextCategories[key] = model;
          categoryCount += 1;
        }
      }
      setAgents(nextAgents);
      setCategories(nextCategories);
      return { agentCount, categoryCount };
    },
    onSuccess: ({ agentCount, categoryCount }) =>
      toast.success(
        t("omo.copyFromPluginDone", {
          agents: agentCount,
          categories: categoryCount,
        }),
      ),
    onError: (error) => toast.error(String(error)),
  });

  const configuredAgents = Object.values(agents).filter(
    (model) => model.trim().length > 0,
  ).length;
  const configuredCategories = Object.values(categories).filter(
    (model) => model.trim().length > 0,
  ).length;

  return (
    <section
      data-omo-native-agent-models
      className="space-y-3 rounded-lg border border-border bg-surface p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <h3 className="text-body font-medium text-fg-1">
            {t("omo.agentModels")}
          </h3>
          <p className="mt-0.5 truncate text-caption text-fg-2">
            {data?.path ?? ""}
          </p>
          <p className="mt-0.5 text-caption text-fg-3">
            已配置 {configuredAgents} 个 Agent，{configuredCategories} 个
            Category · 可选已配置模型 {modelOptions.length} 个
          </p>
        </div>
        <div className="flex shrink-0 gap-2">
          <Button
            variant="neutral"
            size="compact"
            onClick={() => copy.mutate()}
            disabled={copy.isPending}
          >
            {t("omo.copyFromPlugin")}
          </Button>
          <Button
            size="compact"
            onClick={() => save.mutate()}
            disabled={save.isPending}
          >
            {t("common.save")}
          </Button>
        </div>
      </div>

      <Group title="Agent" count={Object.keys(OMO_NATIVE_AGENTS).length}>
        {AGENT_GROUPS.map((group) => {
          const keys = Object.entries(OMO_NATIVE_AGENTS)
            .filter(([, meta]) => meta.group === group.key)
            .map(([key]) => key);
          return (
            <div key={group.key} className="pt-1">
              <div className="text-caption text-fg-3">{group.title}</div>
              {keys.map((key) => (
                <Row
                  key={key}
                  label={OMO_NATIVE_AGENTS[key].name}
                  hint={OMO_NATIVE_AGENTS[key].zh}
                  value={agents[key] ?? ""}
                  options={modelOptions}
                  onChange={(model) =>
                    setAgents((current) => ({ ...current, [key]: model }))
                  }
                />
              ))}
            </div>
          );
        })}
      </Group>

      <Group title="Category" count={Object.keys(OMO_NATIVE_CATEGORIES).length}>
        {Object.entries(OMO_NATIVE_CATEGORIES).map(([key, zh]) => (
          <Row
            key={key}
            label={key}
            hint={zh}
            value={categories[key] ?? ""}
            options={modelOptions}
            onChange={(model) =>
              setCategories((current) => ({ ...current, [key]: model }))
            }
          />
        ))}
      </Group>
    </section>
  );
}
