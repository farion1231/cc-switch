import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { omoApi, omoNativeApi } from "@/lib/api/omo";

export const OMO_NATIVE_AGENTS = [
  "explore",
  "librarian",
  "plan-consultant",
  "plan-reviewer",
  "omo-native-code-reviewer",
  "omo-native-gate-reviewer",
  "omo-native-qa-executor",
] as const;

export const OMO_NATIVE_CATEGORIES = [
  "architect",
  "artistry",
  "deep-high",
  "deep-low",
  "quick",
  "ultrabrain",
  "unspecified-high",
  "unspecified-low",
  "visual-engineering",
  "writing",
] as const;

type Section = Record<string, unknown>;
type Draft = Record<string, string>;

function modelOf(section: Section | undefined, key: string): string {
  const entry = section?.[key];
  if (!entry || typeof entry !== "object") return "";
  const model = (entry as Record<string, unknown>).model;
  return typeof model === "string" ? model : "";
}

function toDraft(section: Section | undefined, keys: readonly string[]): Draft {
  return Object.fromEntries(keys.map((key) => [key, modelOf(section, key)]));
}

export function toSection(draft: Draft): Section {
  return Object.fromEntries(
    Object.entries(draft)
      .map(([key, model]) => [key, model.trim()] as const)
      .filter(([, model]) => model.length > 0)
      .map(([key, model]) => [key, { model }]),
  );
}

function ModelList({
  keys,
  draft,
  label,
  onChange,
}: {
  keys: readonly string[];
  draft: Draft;
  label: string;
  onChange: (key: string, model: string) => void;
}) {
  return (
    <div className="min-w-0">
      <div className="mb-2 text-caption font-medium text-fg-2">{label}</div>
      <div className="space-y-1.5">
        {keys.map((key) => (
          <label key={key} className="flex items-center gap-2">
            <span className="w-44 shrink-0 truncate font-mono text-caption text-fg-1">
              {key}
            </span>
            <input
              aria-label={key}
              value={draft[key] ?? ""}
              onChange={(event) => onChange(key, event.target.value)}
              placeholder="provider/model"
              className="h-8 min-w-0 flex-1 rounded-control border border-border bg-app px-2 font-mono text-caption text-fg-1 outline-none focus:border-accent"
            />
          </label>
        ))}
      </div>
    </div>
  );
}

export function OmoNativeAgentModelsCard() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data } = useQuery({
    queryKey: ["omo-native-agent-models"],
    queryFn: omoNativeApi.readAgentModels,
    staleTime: 30_000,
  });
  const [agents, setAgents] = useState<Draft>({});
  const [categories, setCategories] = useState<Draft>({});

  useEffect(() => {
    if (!data) return;
    setAgents(toDraft(data.agents, OMO_NATIVE_AGENTS));
    setCategories(toDraft(data.categories, OMO_NATIVE_CATEGORIES));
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
      const legacyDeep = modelOf(sourceCategories, "deep");
      const nextAgents = { ...agents };
      const nextCategories = { ...categories };
      let agentCount = 0;
      let categoryCount = 0;
      for (const key of OMO_NATIVE_AGENTS) {
        const model = modelOf(sourceAgents, key);
        if (model) {
          nextAgents[key] = model;
          agentCount += 1;
        }
      }
      for (const key of OMO_NATIVE_CATEGORIES) {
        const model =
          modelOf(sourceCategories, key) ||
          (key === "deep-high" || key === "deep-low" ? legacyDeep : "");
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

  return (
    <section
      data-omo-native-agent-models
      className="rounded-lg border border-border bg-surface p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <h3 className="text-strong text-fg-1">{t("omo.agentModels")}</h3>
          {data?.path ? (
            <p className="mt-0.5 truncate font-mono text-caption text-fg-2">
              {data.path}
            </p>
          ) : null}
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
      <div className="mt-4 grid gap-5 md:grid-cols-2">
        <ModelList
          keys={OMO_NATIVE_AGENTS}
          draft={agents}
          label={t("omo.mainAgents")}
          onChange={(key, model) =>
            setAgents((current) => ({ ...current, [key]: model }))
          }
        />
        <ModelList
          keys={OMO_NATIVE_CATEGORIES}
          draft={categories}
          label={t("omo.categories")}
          onChange={(key, model) =>
            setCategories((current) => ({ ...current, [key]: model }))
          }
        />
      </div>
    </section>
  );
}
