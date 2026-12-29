import { useTranslation } from "react-i18next";
import { Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Checkbox } from "@/components/ui/checkbox";
import { FormLabel } from "@/components/ui/form";
import { ImeSafeInput } from "@/components/ui/ime-safe-input";
import { Input } from "@/components/ui/input";
import { useModelMetadataFill } from "@/hooks/useModelMetadataFill";
import { useCommittableRef } from "@/hooks/useLatestRef";
import type { FetchedModel } from "@/lib/api/model-fetch";
import type { ClaudeStackModel } from "@/types";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import {
  fillClaudeStackModel,
  metadataFilledAnything,
} from "./modelMetadataFill";
import { ModelDropdown } from "./shared";
import {
  hasClaudeOneMMarker,
  stripClaudeOneMMarker,
} from "./hooks/useModelState";

/** 表单里的一行：多一个只在前端用的行 id，删行时输入框不串位。 */
export type ClaudeStackModelRow = ClaudeStackModel & {
  rowId: string;
  /** 显示名由补全生成时的值；用户改过名称后不再跟随模型。 */
  displayNameAuto?: string;
};

let nextRowId = 0;

export function createClaudeStackModelRow(
  seed?: Partial<ClaudeStackModel>,
): ClaudeStackModelRow {
  nextRowId += 1;
  return { model: "", ...seed, rowId: `stack-model-${nextRowId}` };
}

/**
 * 存进 `meta.stackModels` 的样子：去掉空行，模型名里写的 `[1M]` 换成 `oneM`，同名的合并
 * （有一处勾了 1M 就按 1M，显示名取第一个填了的）。
 */
export function normalizeClaudeStackModels(
  rows: ClaudeStackModel[],
): ClaudeStackModel[] {
  const result: ClaudeStackModel[] = [];
  for (const row of rows) {
    const raw = row.model.trim();
    const model = stripClaudeOneMMarker(raw).trim();
    if (!model) continue;
    const oneM = row.oneM === true || hasClaudeOneMMarker(raw);
    const displayName = row.displayName?.trim() || undefined;
    const existing = result.find((entry) => entry.model === model);
    if (existing) {
      if (oneM) existing.oneM = true;
      if (!existing.displayName && displayName) {
        existing.displayName = displayName;
      }
      continue;
    }
    result.push({
      model,
      ...(displayName ? { displayName } : {}),
      ...(oneM ? { oneM: true } : {}),
    });
  }
  return result;
}

/** 模型映射里的字段：`ANTHROPIC_MODEL` 和各档，按后端 `mode::stack::mapped_models` 的顺序。 */
const MAPPED_MODEL_FIELDS: Array<[string, string | null]> = [
  ["ANTHROPIC_MODEL", null],
  ["ANTHROPIC_DEFAULT_OPUS_MODEL", "ANTHROPIC_DEFAULT_OPUS_MODEL_NAME"],
  ["ANTHROPIC_DEFAULT_SONNET_MODEL", "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME"],
  ["ANTHROPIC_DEFAULT_HAIKU_MODEL", "ANTHROPIC_DEFAULT_HAIKU_MODEL_NAME"],
  ["ANTHROPIC_DEFAULT_FABLE_MODEL", "ANTHROPIC_DEFAULT_FABLE_MODEL_NAME"],
];

/**
 * 没配列表时后端发布的模型（和 `mode::stack::mapped_models` 一致）：模型映射里的主模型和
 * 各档，按去掉 1M 标记后的名字去重，有一处带标记就按 1M，显示名取对应档位的。
 */
export function claudeStackModelsFromEnv(
  env: Record<string, unknown> | undefined,
): ClaudeStackModel[] {
  const rows: ClaudeStackModel[] = [];
  for (const [modelKey, nameKey] of MAPPED_MODEL_FIELDS) {
    const raw = env?.[modelKey];
    if (typeof raw !== "string") continue;
    const nameRaw = nameKey ? env?.[nameKey] : undefined;
    rows.push({
      model: raw,
      displayName: typeof nameRaw === "string" ? nameRaw : undefined,
    });
  }
  return normalizeClaudeStackModels(rows);
}

interface ClaudeStackModelsFieldProps {
  rows: ClaudeStackModelRow[];
  onRowsChange: (rows: ClaudeStackModelRow[]) => void;
  /** 从上游取到的模型：批量勾选和每行的下拉都用它。 */
  fetchedModels: FetchedModel[];
  onFetchModels: () => void;
  isFetchingModels: boolean;
  /** 供应商地址：选择弹窗按它查各模型的窗口等参数。 */
  baseUrl?: string;
}

/**
 * Stack 模式下这家发布到 Claude Code 模型选择器里的模型。第一个是这家的默认模型：这家被
 * 设为默认时，Claude Code 启动用它，没单独配映射的档位也用它。
 */
export function ClaudeStackModelsField({
  rows,
  onRowsChange,
  fetchedModels,
  onFetchModels,
  isFetchingModels,
  baseUrl = "",
}: ClaudeStackModelsFieldProps) {
  const { t } = useTranslation();
  const [rowsRef, commitRows] = useCommittableRef(rows, onRowsChange);
  const fillModelMetadata = useModelMetadataFill({
    baseUrl,
    presets: () => [],
    prefetch: fetchedModels.length > 0,
    fetchedModels,
    fetchedFrom: baseUrl,
  });

  const fillRowMetadata = (
    rowId: string,
    modelId: string,
    silent?: boolean,
  ) => {
    fillModelMetadata(
      modelId,
      (metadata) => {
        const current = rowsRef.current.find((row) => row.rowId === rowId);
        if (
          !current ||
          stripClaudeOneMMarker(current.model).trim() !== modelId
        ) {
          return false;
        }
        const filled = fillClaudeStackModel(current, metadata);
        if (metadataFilledAnything(current, filled)) {
          if (
            metadata.displayName &&
            (!current.displayName?.trim() ||
              current.displayName.trim() === current.model.trim())
          ) {
            filled.displayNameAuto = metadata.displayName;
          }
          commitRows(
            rowsRef.current.map((row) => (row.rowId === rowId ? filled : row)),
          );
          return true;
        }
        return false;
      },
      { silent },
    );
  };

  const updateRow = (rowId: string, patch: Partial<ClaudeStackModelRow>) =>
    commitRows(
      rowsRef.current.map((row) =>
        row.rowId === rowId ? { ...row, ...patch } : row,
      ),
    );

  const applyFetchedModels = ({ add, remove }: FetchedModelSelection) => {
    const removed = new Set(remove);
    const kept = rows.filter(
      (row) => !removed.has(stripClaudeOneMMarker(row.model).trim()),
    );
    const configured = new Set(
      kept.map((row) => stripClaudeOneMMarker(row.model).trim()),
    );
    const additions = add
      .filter((id) => !configured.has(id))
      .map((id) => createClaudeStackModelRow({ model: id }));
    commitRows([...kept, ...additions]);
    for (const row of additions) {
      fillRowMetadata(row.rowId, stripClaudeOneMMarker(row.model).trim(), true);
    }
  };

  return (
    <div className="space-y-3">
      <div className="space-y-1">
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-0.5">
            <FormLabel>
              {t("providerForm.stackModelsLabel", { defaultValue: "模型列表" })}
            </FormLabel>
            <HelpTip
              title={t("providerForm.stackModelsLabel", {
                defaultValue: "模型列表",
              })}
            >
              {t("providerForm.stackModelDefaultHelp", {
                defaultValue:
                  "这些模型会出现在 Claude Code 的 /model 里，选中后请求直达这家。第一行是默认模型，也会写成这张卡的 ANTHROPIC_MODEL。",
              })}
            </HelpTip>
          </div>
          <div className="flex gap-2">
            <FetchedModelPicker
              models={fetchedModels}
              configuredModelIds={rows.map((row) =>
                stripClaudeOneMMarker(row.model).trim(),
              )}
              onApply={applyFetchedModels}
              onFetch={onFetchModels}
              isFetching={isFetchingModels}
              metadataSource={{ baseUrl }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() =>
                onRowsChange([...rows, createClaudeStackModelRow()])
              }
              className="h-7 gap-1"
            >
              <Plus className="h-3.5 w-3.5" />
              {t("providerForm.addStackModel", { defaultValue: "手动添加" })}
            </Button>
          </div>
        </div>
      </div>

      {rows.length === 0 ? (
        <p className="text-xs leading-relaxed text-fg-2">
          {t("providerForm.stackModelsEmpty", {
            defaultValue:
              "未配置模型：把这家加入聚合后，模型选择器里不会多出它的模型",
          })}
        </p>
      ) : (
        <div className="space-y-2">
          <div className="hidden grid-cols-[1fr_minmax(0,1fr)_64px_36px] gap-2 px-1 text-xs font-medium text-fg-2 md:grid">
            <span>
              {t("providerForm.modelDisplayNameLabel", {
                defaultValue: "显示名称",
              })}
            </span>
            <span>
              {t("providerForm.requestModelLabel", {
                defaultValue: "实际请求模型",
              })}
            </span>
            <span>
              {t("providerForm.modelOneMLabel", { defaultValue: "1M" })}
            </span>
            <span />
          </div>
          {rows.map((row) => {
            const modelBase = stripClaudeOneMMarker(row.model).trim();
            return (
              <div
                key={row.rowId}
                className="grid grid-cols-1 gap-2 md:grid-cols-[1fr_minmax(0,1fr)_64px_36px]"
              >
                <ImeSafeInput
                  value={row.displayName ?? ""}
                  onValueChange={(value) =>
                    updateRow(row.rowId, {
                      displayName: value,
                      displayNameAuto: undefined,
                    })
                  }
                  placeholder={
                    modelBase ||
                    t("providerForm.modelDisplayNamePlaceholder", {
                      defaultValue: "例如 DeepSeek V4.1 Flash",
                    })
                  }
                  aria-label={t("providerForm.modelDisplayNameLabel", {
                    defaultValue: "显示名称",
                  })}
                  autoComplete="off"
                />
                <div className="flex gap-1">
                  <Input
                    value={row.model}
                    onChange={(event) => {
                      const autoName =
                        row.displayNameAuto !== undefined &&
                        row.displayName?.trim() === row.displayNameAuto.trim();
                      updateRow(row.rowId, {
                        model: event.target.value,
                        ...(autoName ? { displayName: undefined } : {}),
                      });
                    }}
                    placeholder={t("providerForm.stackModelPlaceholder", {
                      defaultValue: "例如 deepseek-flash",
                    })}
                    aria-label={t("providerForm.requestModelLabel", {
                      defaultValue: "实际请求模型",
                    })}
                    autoComplete="off"
                    className="flex-1"
                  />
                  {fetchedModels.length > 0 && (
                    <ModelDropdown
                      models={fetchedModels}
                      onSelect={(id) => {
                        const autoName =
                          row.displayNameAuto !== undefined &&
                          row.displayName?.trim() ===
                            row.displayNameAuto.trim();
                        updateRow(row.rowId, {
                          model: id,
                          ...(autoName ? { displayName: undefined } : {}),
                        });
                        fillRowMetadata(
                          row.rowId,
                          stripClaudeOneMMarker(id).trim(),
                        );
                      }}
                    />
                  )}
                </div>
                <label className="flex h-9 items-center gap-2 text-sm text-fg-2">
                  <Checkbox
                    checked={
                      row.oneM === true || hasClaudeOneMMarker(row.model)
                    }
                    onCheckedChange={(checked) =>
                      updateRow(row.rowId, {
                        model: stripClaudeOneMMarker(row.model),
                        oneM: checked === true,
                      })
                    }
                  />
                  {t("providerForm.modelOneMLabel", { defaultValue: "1M" })}
                </label>
                <HoverTip content={t("common.delete")}>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    onClick={() =>
                      onRowsChange(
                        rows.filter((other) => other.rowId !== row.rowId),
                      )
                    }
                    aria-label={t("common.delete")}
                    className="h-9 w-9 text-fg-2 hover:text-destructive"
                  >
                    <Trash2 className="h-4 w-4" />
                  </Button>
                </HoverTip>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
