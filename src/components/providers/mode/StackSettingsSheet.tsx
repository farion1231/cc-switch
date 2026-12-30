import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronRight, Copy } from "lucide-react";
import { copyText } from "@/lib/clipboard";
import { toast } from "@/lib/toast";
import type { Settings } from "@/types";
import type { ProxyStackNotice, ProxyStackSubagentModel } from "@/types/proxy";
import { settingsApi } from "@/lib/api";
import { useSettingsQuery } from "@/lib/query";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  Sheet,
  SheetBody,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import {
  StackSubagentFields,
  stackSubagentSettings,
  stackSubagentValue,
} from "./StackSubagentFields";
import { HelpTip } from "@/components/ui/help-tip";
import { CodexPauseOfficialLoginSection } from "./CodexPauseOfficialLogin";

// Radix Select 不收空值：代表「不写覆盖、用 Codex 的默认审批模型」。
const CODEX_DEFAULT_REVIEWER = "__codex_default__";

const warningClass =
  "rounded-control bg-warning-soft px-3 py-2 text-caption text-warning-text";

interface StackSettingsSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** 包括默认供应商作为普通成员时的候选项，不能直接当作已发布的 ID。 */
  models: ProxyStackSubagentModel[];
  routeId?: string | null;
  notice?: ProxyStackNotice;
  /** 默认那家是官方：合并目录里有官方的 codex-auto-review，自动审批默认用它 */
  routeOfficial?: boolean;
}

function StackModelIds({
  models,
  routeId,
  routeOfficial,
  notice,
}: Pick<
  StackSettingsSheetProps,
  "models" | "routeId" | "routeOfficial" | "notice"
>) {
  const { t } = useTranslation();
  if (notice && notice !== "officialModelsBundled") return null;

  // 默认供应商发布原生 ID。官方已有独立的原生行；第三方只去掉第一个 / 之前的路由前缀。
  const entries = models.flatMap(({ id, providerId, displayName }) => {
    if (providerId === routeId && id.startsWith("ccs-")) {
      if (routeOfficial) return [];
      id = id.replace(/^ccs-[^/]+\//, "");
    }
    return [{ id, displayName }];
  });
  if (!entries.length) return null;

  const copy = async (id: string) => {
    try {
      await copyText(id);
      toast.success(t("mode.stackSettings.modelIdCopied"));
    } catch {
      toast.error(t("prompts.copyFailed"));
    }
  };

  return (
    <details className="group rounded-control border border-border">
      <summary className="flex cursor-pointer items-center gap-1.5 px-3 py-2 text-caption font-semibold text-fg-2 hover:text-fg-1 [&::-webkit-details-marker]:hidden">
        <ChevronRight className="size-4 group-open:rotate-90" aria-hidden />
        {t("mode.stackSettings.modelIds")}
        <span className="ms-auto font-normal tabular-nums">
          {entries.length}
        </span>
      </summary>
      <div className="max-h-56 overflow-y-auto border-t border-border p-1">
        {entries.map(({ id, displayName }) => (
          <button
            key={id}
            type="button"
            onClick={() => void copy(id)}
            className="flex w-full items-center gap-2 rounded-control px-2 py-1.5 text-start text-caption hover:bg-subtle focus-visible:bg-subtle"
          >
            <span className="sr-only">{t("common.copy")}</span>
            <span className="min-w-0 flex-1">
              <span className="block truncate text-fg-2" title={displayName}>
                {displayName}
              </span>
              <code
                dir="ltr"
                className="block text-fg-1 [overflow-wrap:anywhere]"
              >
                {id}
              </code>
            </span>
            <Copy className="size-4 shrink-0 text-fg-2" aria-hidden />
          </button>
        ))}
      </div>
    </details>
  );
}

/**
 * Codex 聚合页签上的「聚合设置 ›」：最上面是「暂停使用官方登录」，下面是子代理默认用的模型
 * 和推理强度、经典子代理开关、自动审批（Auto Review）用的模型。都是设备级设置，改了就保存；后端按合并目录校验再写进
 * 客户端（不在目录里就用默认：子代理跟随主模型，审批用 Codex 的默认）。
 */
export function StackSettingsSheet({
  open,
  onOpenChange,
  models: candidates,
  routeId,
  notice,
  routeOfficial = false,
}: StackSettingsSheetProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { data: settings } = useSettingsQuery();
  const [saving, setSaving] = useState(false);

  const save = async (patch: Partial<Settings>) => {
    setSaving(true);
    try {
      const current = await settingsApi.get();
      await settingsApi.save({ ...current, ...patch });
    } catch (error) {
      console.error("[StackSettingsSheet] Failed to save", error);
      toast.error(
        t("mode.stackSettings.saveFailed", {
          error: extractErrorMessage(error),
        }),
      );
    } finally {
      await queryClient.invalidateQueries({ queryKey: ["settings"] });
      // 经典开关、审批模型会改合并目录：「Codex 还在用旧的模型列表」提示要重新算
      await queryClient.invalidateQueries({
        queryKey: ["providers", "codex", "stack"],
      });
      setSaving(false);
    }
  };

  // 默认供应商只有官方原生模型能作为子代理选项，审批选项保持原来的范围。
  const models = candidates.filter(
    (model) => model.providerId !== routeId || !model.id.startsWith("ccs-"),
  );
  const autoReviewModels = models.filter((model) =>
    model.id.startsWith("ccs-"),
  );
  const autoReviewModel = settings?.codexStackAutoReviewModel || undefined;
  const autoReviewSelected = autoReviewModels.find(
    (candidate) => candidate.id === autoReviewModel,
  );
  // 选过的模型不在名单里了：后端不写，用 Codex 的默认审批模型
  const autoReviewUnavailable =
    autoReviewModel !== undefined && autoReviewSelected === undefined;
  const autoReviewLabel = t("mode.stackSettings.autoReviewModel");

  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent width={420} closeLabel={t("common.close")}>
        <SheetHeader>
          <SheetTitle>{t("mode.stackSettings.title")}</SheetTitle>
          <SheetDescription>{APP_DISPLAY_NAME.codex}</SheetDescription>
        </SheetHeader>
        <SheetBody className="space-y-3">
          <CodexPauseOfficialLoginSection />
          <StackModelIds
            models={candidates}
            routeId={routeId}
            routeOfficial={routeOfficial}
            notice={notice}
          />
          <StackSubagentFields
            models={models}
            value={stackSubagentValue(settings)}
            onChange={(value) => void save(stackSubagentSettings(value))}
            disabled={saving}
          />
          <p className="text-caption text-fg-2">
            {t("mode.stackSettings.subagentDescription")}
          </p>

          <div className="space-y-1.5 border-t border-border pt-3">
            <div className="flex items-center gap-1">
              <label className="text-caption font-semibold text-fg-2">
                {autoReviewLabel}
              </label>
              <HelpTip title={autoReviewLabel}>
                {t("mode.stackSettings.autoReviewDescription")}
              </HelpTip>
            </div>
            <Select
              value={autoReviewModel ?? CODEX_DEFAULT_REVIEWER}
              onValueChange={(next) =>
                void save({
                  codexStackAutoReviewModel:
                    next === CODEX_DEFAULT_REVIEWER ? undefined : next,
                })
              }
              disabled={saving}
            >
              <SelectTrigger className="h-9" aria-label={autoReviewLabel}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent className="z-[70]">
                <SelectItem value={CODEX_DEFAULT_REVIEWER}>
                  {routeOfficial
                    ? t("mode.stackSettings.autoReviewDefaultOfficial")
                    : t("mode.stackSettings.autoReviewDefaultMain")}
                </SelectItem>
                {autoReviewModels.map((candidate) => (
                  <SelectItem key={candidate.id} value={candidate.id}>
                    {candidate.displayName}
                  </SelectItem>
                ))}
                {autoReviewUnavailable && (
                  <SelectItem value={autoReviewModel}>
                    {t("mode.stackSettings.unavailableOption", {
                      model: autoReviewModel,
                    })}
                  </SelectItem>
                )}
              </SelectContent>
            </Select>
            {autoReviewUnavailable && (
              <p
                data-testid="stack-auto-review-unavailable"
                className={warningClass}
              >
                {t("mode.stackSettings.autoReviewUnavailable")}
              </p>
            )}
            <p className="text-caption text-fg-2">
              {t("mode.stackSettings.autoReviewRestartNote")}
            </p>
          </div>
        </SheetBody>
      </SheetContent>
    </Sheet>
  );
}
