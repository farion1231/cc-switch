import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { OmoFormFields } from "@/components/providers/forms/OmoFormFields";
import { ProviderIconBox } from "@/components/ProviderIconBox";
import { useProvidersQuery } from "@/lib/query/queries";
import { omoNativeApi } from "@/lib/api/omo";
import {
  buildOmoProfilePreview,
  type OmoAgentDef,
  type OmoCategoryDef,
} from "@/types/omo";

type AgentGroup = "research" | "plan" | "review";

export const OMO_NATIVE_AGENTS: Record<
  string,
  { name: string; zh: string; group: AgentGroup }
> = {
  explore: { name: "explore", zh: "代码库检索", group: "research" },
  librarian: { name: "librarian", zh: "文档与依赖研究", group: "research" },
  "plan-consultant": { name: "plan-consultant", zh: "规划顾问", group: "plan" },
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

type Section = Record<string, Record<string, unknown>>;
type ModelOption = { value: string; label: string };

export function toSection(section: Section): Section {
  return Object.fromEntries(
    Object.entries(section)
      .filter(
        ([, entry]) => typeof entry.model === "string" && entry.model.trim(),
      )
      .map(([key, entry]) => [
        key,
        { ...entry, model: (entry.model as string).trim() },
      ]),
  );
}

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
        model && typeof model === "object"
          ? (model as Record<string, unknown>).id
          : undefined;
      if (typeof id !== "string" || !id) return [];
      const name =
        model && typeof model === "object"
          ? (model as Record<string, unknown>).name
          : undefined;
      return [
        {
          value: `${providerId}/${id}`,
          label: `${provider.name || providerId} / ${typeof name === "string" && name ? name : id}`,
        },
      ];
    });
  });
}

const AGENT_TOOLTIPS: Record<string, string> = {
  explore: "omo.agentTooltip.explore",
  librarian: "omo.agentTooltip.librarian",
  "plan-consultant": "omo.agentTooltip.metis",
  "plan-reviewer": "omo.agentTooltip.momus",
  "omo-native-code-reviewer": "omo.agentTooltip.oracle",
  "omo-native-gate-reviewer": "omo.agentTooltip.momus",
  "omo-native-qa-executor": "omo.agentTooltip.sisyphusJunior",
};
const CATEGORY_TOOLTIPS: Record<string, string> = {
  architect: "omo.categoryTooltip.deep",
  artistry: "omo.categoryTooltip.artistry",
  deep: "omo.categoryTooltip.deep",
  quick: "omo.categoryTooltip.quick",
  ultrabrain: "omo.categoryTooltip.ultrabrain",
  "unspecified-low": "omo.categoryTooltip.unspecifiedLow",
  "unspecified-high": "omo.categoryTooltip.unspecifiedHigh",
  "visual-engineering": "omo.categoryTooltip.visualEngineering",
  writing: "omo.categoryTooltip.writing",
};

const agentCatalog: OmoAgentDef[] = Object.entries(OMO_NATIVE_AGENTS).map(
  ([key, value]) => ({
    key,
    display: value.name,
    descKey: value.zh,
    tooltipKey: AGENT_TOOLTIPS[key] ?? "omo.agentTooltip.explore",
    group: value.group,
  }),
);
const categoryCatalog: OmoCategoryDef[] = Object.entries(
  OMO_NATIVE_CATEGORIES,
).map(([key, label]) => ({
  key,
  display: key,
  descKey: label,
  tooltipKey: CATEGORY_TOOLTIPS[key] ?? "omo.categoryTooltip.deep",
}));
const groupLabels = {
  research: "研究 Research",
  plan: "规划 Plan",
  review: "评审与验收 Review",
};

export function OmoNativeAgentModelsCard({
  modelOptions: providedModelOptions,
}: {
  modelOptions?: ModelOption[];
} = {}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: providersData } = useProvidersQuery("omo-native");
  const queriedModelOptions = useMemo(
    () => collectNativeModelOptions(providersData?.providers ?? {}),
    [providersData],
  );
  const modelOptions = providedModelOptions ?? queriedModelOptions;
  const { data, refetch } = useQuery({
    queryKey: ["omo-native-agent-models"],
    queryFn: omoNativeApi.readAgentModels,
    staleTime: 30_000,
  });
  const [agents, setAgents] = useState<Section>({});
  const [categories, setCategories] = useState<Section>({});
  const [otherFieldsStr, setOtherFieldsStr] = useState("");
  const cardRef = useRef<HTMLDivElement>(null);
  // `resetDrafts` runs after `data` arrives; draft persistence must not write
  // the empty pre-hydration store over the file.
  const draftsHydratedRef = useRef(false);
  const bypassFormSubmitRef = useRef(false);
  const preview = useMemo(
    () =>
      JSON.stringify(
        buildOmoProfilePreview(agents, categories, otherFieldsStr),
        null,
        2,
      ),
    [agents, categories, otherFieldsStr],
  );

  const resetDrafts = (next = data) => {
    if (!next) return;
    draftsHydratedRef.current = true;
    setAgents(next.agents as Section);
    setCategories(next.categories as Section);
    setOtherFieldsStr("");
  };

  useEffect(() => resetDrafts(), [data]);

  const save = useMutation({
    mutationFn: () =>
      omoNativeApi.writeAgentModels(toSection(agents), toSection(categories)),
    onSuccess: (saved) => {
      queryClient.setQueryData(["omo-native-agent-models"], saved);
      toast.success(t("omo.globalConfigSaved"));
    },
    onError: (error) => toast.error(String(error)),
  });

  // In the provider editor this card sits inside ProviderForm's
  // `provider-form`. The panel's 保存 submits that form and never calls this
  // card, so unsaved drafts are silently dropped. Persist them first and only
  // then let the form submit (which closes the editor) continue.
  useEffect(() => {
    const form = cardRef.current?.closest("form");
    if (!form) return;

    const hasUnsavedDrafts = () => {
      if (!data) return false;
      const savedAgents = toSection((data.agents ?? {}) as Section);
      const savedCategories = toSection((data.categories ?? {}) as Section);
      return (
        JSON.stringify(toSection(agents)) !== JSON.stringify(savedAgents) ||
        JSON.stringify(toSection(categories)) !==
          JSON.stringify(savedCategories)
      );
    };

    const handleFormSubmit = (event: SubmitEvent) => {
      if (bypassFormSubmitRef.current) {
        bypassFormSubmitRef.current = false;
        return;
      }
      if (!draftsHydratedRef.current || !hasUnsavedDrafts()) return;

      event.preventDefault();
      event.stopPropagation();
      void save
        .mutateAsync()
        .then(() => {
          bypassFormSubmitRef.current = true;
          try {
            form.requestSubmit();
          } finally {
            bypassFormSubmitRef.current = false;
          }
        })
        .catch(() => {
          // onError already reports it; keep the editor open so the user can retry.
        });
    };

    form.addEventListener("submit", handleFormSubmit, true);
    return () => form.removeEventListener("submit", handleFormSubmit, true);
  }, [agents, categories, data, save]);

  const pickRecommended = (key: string) => {
    const pattern = /deep|ultrabrain|architect|consultant|reviewer/.test(key)
      ? /opus|gpt-6|sol|pro|strong|max/i
      : /flash|mini|haiku|fast|small|luna/i;
    return (
      modelOptions.find((option) => pattern.test(option.value))?.value ??
      modelOptions[0]?.value ??
      ""
    );
  };

  return (
    <div ref={cardRef} className="space-y-2" data-omo-native-agent-models>
      <div className="flex items-center gap-2">
        <ProviderIconBox icon="omo" name="OmO Native" />
        <span className="text-sm font-medium">{t("omo.agentModels")}</span>
        <span className="text-xs text-fg-2">{data?.path ?? ""}</span>
      </div>
      <OmoFormFields
        modelOptions={modelOptions}
        agents={agents}
        onAgentsChange={setAgents}
        categories={categories}
        onCategoriesChange={setCategories}
        otherFieldsStr={otherFieldsStr}
        onOtherFieldsStrChange={setOtherFieldsStr}
        agentCatalog={agentCatalog}
        categoryCatalog={categoryCatalog}
        agentGroupLabels={groupLabels}
        importLocal={async () => {
          const result = await refetch();
          const loaded = result.data;
          if (!loaded)
            throw new Error("No OmO Native agent models were loaded");
          return {
            agents: loaded.agents as Section,
            categories: loaded.categories as Section,
            filePath: loaded.path,
          };
        }}
        recommendedModelForSlot={pickRecommended}
        showFooter
        onCancel={() => resetDrafts()}
        onSave={() => save.mutate()}
        saveDisabled={save.isPending}
        configPreview={preview}
      />
    </div>
  );
}
