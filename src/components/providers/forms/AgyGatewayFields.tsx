import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowUp, Plus, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { FormLabel } from "@/components/ui/form";
import { HelpTip } from "@/components/ui/help-tip";
import { HoverTip } from "@/components/ui/hover-tip";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "@/lib/toast";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import {
  FetchedModelPicker,
  type FetchedModelSelection,
} from "./FetchedModelPicker";
import { ModelDropdown } from "./shared";

/** 没填地址的 Key 卡走 Google 自己的 Gemini API（同后端 `GOOGLE_GEMINI_API_URL`） */
const GOOGLE_GEMINI_API_URL = "https://generativelanguage.googleapis.com";

export type AgyWireProtocol = "genai" | "openai";

/** 模型列表的一行：多一个只在前端用的行 id，删行时输入框不串位。 */
export interface AgyModelRow {
  rowId: string;
  id: string;
}

let nextRowId = 0;

function modelRow(id = ""): AgyModelRow {
  nextRowId += 1;
  return { rowId: `agy-model-${nextRowId}`, id };
}

/**
 * 供应商行 `gateway` 对象的表单草稿。表单不管的键（`customHeaders` 等）原样放在 `rest`，
 * 保存时写回，不因为编辑一次就丢掉。
 */
export interface AgyGatewayDraft {
  wireProtocol: AgyWireProtocol;
  /** 模型 ID，第一行是默认模型 */
  models: AgyModelRow[];
  caCertPath: string;
  rest: Record<string, unknown>;
}

export function agyGatewayFromSettings(settings: unknown): AgyGatewayDraft {
  const raw =
    settings && typeof settings === "object"
      ? (settings as Record<string, unknown>).gateway
      : undefined;
  const gateway =
    raw && typeof raw === "object" && !Array.isArray(raw)
      ? (raw as Record<string, unknown>)
      : {};
  const { wireProtocol, models, defaultModel, caCertPath, ...rest } = gateway;
  const ids = Array.isArray(models)
    ? models.filter((id): id is string => typeof id === "string" && !!id.trim())
    : [];
  // 默认模型排到第一个，表单里「第一个就是默认」
  if (typeof defaultModel === "string" && ids.includes(defaultModel)) {
    ids.splice(ids.indexOf(defaultModel), 1);
    ids.unshift(defaultModel);
  }
  return {
    wireProtocol: wireProtocol === "openai" ? "openai" : "genai",
    models: ids.map((id) => modelRow(id)),
    caCertPath: typeof caCertPath === "string" ? caCertPath : "",
    rest,
  };
}

/** 草稿里的模型 ID：去空、去重，保持顺序（第一个是默认）。 */
export function agyModelIds(draft: AgyGatewayDraft): string[] {
  const ids: string[] = [];
  for (const row of draft.models) {
    const id = row.id.trim();
    if (id && !ids.includes(id)) ids.push(id);
  }
  return ids;
}

/** 草稿 → 行的 `gateway` 对象；全是默认值时返回 undefined，不往行里多写一个空对象 */
export function agyGatewayToSettings(
  draft: AgyGatewayDraft,
): Record<string, unknown> | undefined {
  const gateway: Record<string, unknown> = { ...draft.rest };
  if (draft.wireProtocol === "openai") gateway.wireProtocol = "openai";
  const ids = agyModelIds(draft);
  if (ids.length > 0) {
    gateway.models = ids;
    gateway.defaultModel = ids[0];
  }
  const caCertPath = draft.caCertPath.trim();
  if (caCertPath) gateway.caCertPath = caCertPath;
  return Object.keys(gateway).length > 0 ? gateway : undefined;
}

interface AgyGatewayFieldsProps {
  value: AgyGatewayDraft;
  onChange: (value: AgyGatewayDraft) => void;
  apiKey: string;
  baseUrl: string;
}

/**
 * Antigravity 第三方卡的网关选项：写进 `~/.gemini/config/config.json` 的 `gateway` / `models`
 * / `caCertPath`。网关只认模型 ID，不认 agy 清单里的显示名，所以取模型列表直接问接口。
 */
export function AgyGatewayFields({
  value,
  onChange,
  apiKey,
  baseUrl,
}: AgyGatewayFieldsProps) {
  const { t } = useTranslation();
  const [fetchedModels, setFetchedModels] = useState<FetchedModel[]>([]);
  const [isFetching, setIsFetching] = useState(false);

  const handleFetch = useCallback(() => {
    const url = baseUrl.trim() || GOOGLE_GEMINI_API_URL;
    if (!apiKey.trim()) {
      showFetchModelsError(null, t, { hasApiKey: false, hasBaseUrl: true });
      return;
    }
    setIsFetching(true);
    fetchModelsForConfig(
      url,
      apiKey,
      false,
      undefined,
      undefined,
      value.wireProtocol === "genai"
        ? { apiFormat: "google-generative-ai" }
        : undefined,
    )
      .then((models) => {
        setFetchedModels(models);
        if (models.length === 0) {
          toast.info(t("providerForm.fetchModelsEmpty"));
        } else {
          toast.success(
            t("providerForm.fetchModelsSuccess", { count: models.length }),
          );
        }
      })
      .catch((err) => {
        console.warn("[ModelFetch] Failed:", err);
        showFetchModelsError(err, t);
      })
      .finally(() => setIsFetching(false));
  }, [apiKey, baseUrl, value.wireProtocol, t]);

  const setRows = (models: AgyModelRow[]) => onChange({ ...value, models });
  const updateRow = (rowId: string, id: string) =>
    setRows(
      value.models.map((row) => (row.rowId === rowId ? { ...row, id } : row)),
    );

  // 弹窗里勾选的增删：新勾的追加到末尾，取消勾选的移除
  const applyFetchedModels = ({ add, remove }: FetchedModelSelection) => {
    const kept = value.models.filter((row) => !remove.includes(row.id.trim()));
    const existing = new Set(kept.map((row) => row.id.trim()));
    setRows([
      ...kept,
      ...add.filter((id) => !existing.has(id)).map((id) => modelRow(id)),
    ]);
  };

  return (
    <>
      <div className="space-y-2">
        <Label htmlFor="agy-wire-protocol">
          {t("provider.form.agy.protocol")}
        </Label>
        <Select
          value={value.wireProtocol}
          onValueChange={(next) => {
            // Radix Select 在表单里可能回报空串，忽略
            if (next !== "genai" && next !== "openai") return;
            onChange({ ...value, wireProtocol: next });
          }}
        >
          <SelectTrigger id="agy-wire-protocol">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="genai">
              {t("provider.form.agy.protocolGenai")}
            </SelectItem>
            <SelectItem value="openai">
              {t("provider.form.agy.protocolOpenai")}
            </SelectItem>
          </SelectContent>
        </Select>
        <p className="text-caption text-fg-2">
          {t("provider.form.agy.protocolHelp")}
        </p>
      </div>

      <div className="space-y-3">
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-0.5">
            <FormLabel>{t("provider.form.agy.models")}</FormLabel>
            <HelpTip title={t("provider.form.agy.models")}>
              {t("provider.form.agy.modelsHelp")}
            </HelpTip>
          </div>
          <div className="flex gap-2">
            <FetchedModelPicker
              models={fetchedModels}
              configuredModelIds={agyModelIds(value)}
              onApply={applyFetchedModels}
              onFetch={handleFetch}
              isFetching={isFetching}
              metadataSource={{
                baseUrl: baseUrl.trim() || GOOGLE_GEMINI_API_URL,
              }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => setRows([...value.models, modelRow()])}
              className="h-7 gap-1"
            >
              <Plus className="h-3.5 w-3.5" />
              {t("providerForm.addStackModel", { defaultValue: "手动添加" })}
            </Button>
          </div>
        </div>

        {value.models.length === 0 ? (
          <p className="text-xs leading-relaxed text-fg-2">
            {t("provider.form.agy.modelsEmpty")}
          </p>
        ) : (
          <div className="space-y-2">
            {value.models.map((row, index) => (
              <div key={row.rowId} className="flex items-center gap-1">
                <Input
                  value={row.id}
                  onChange={(event) => updateRow(row.rowId, event.target.value)}
                  placeholder="gemini-3.8-flash"
                  aria-label={t("provider.form.agy.models")}
                  autoComplete="off"
                  className="flex-1"
                />
                {fetchedModels.length > 0 && (
                  <ModelDropdown
                    models={fetchedModels}
                    onSelect={(id) => updateRow(row.rowId, id)}
                  />
                )}
                {index === 0 ? (
                  <span className="w-16 shrink-0 text-center text-xs font-medium text-fg-2">
                    {t("provider.form.agy.defaultModel")}
                  </span>
                ) : (
                  <HoverTip content={t("provider.form.agy.setDefaultModel")}>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      className="w-16 shrink-0"
                      aria-label={t("provider.form.agy.setDefaultModel")}
                      onClick={() =>
                        setRows([
                          row,
                          ...value.models.filter(
                            (other) => other.rowId !== row.rowId,
                          ),
                        ])
                      }
                    >
                      <ArrowUp className="h-4 w-4" />
                    </Button>
                  </HoverTip>
                )}
                <HoverTip content={t("common.delete")}>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={t("common.delete")}
                    onClick={() =>
                      setRows(
                        value.models.filter(
                          (other) => other.rowId !== row.rowId,
                        ),
                      )
                    }
                  >
                    <Trash2 className="h-4 w-4" />
                  </Button>
                </HoverTip>
              </div>
            ))}
          </div>
        )}
      </div>

      <div className="space-y-2">
        <Label htmlFor="agy-ca-cert">{t("provider.form.agy.caCertPath")}</Label>
        <Input
          id="agy-ca-cert"
          type="text"
          value={value.caCertPath}
          onChange={(e) => onChange({ ...value, caCertPath: e.target.value })}
          placeholder="/path/to/ca.pem"
          autoComplete="off"
        />
        <p className="text-caption text-fg-2">
          {t("provider.form.agy.caCertPathHelp")}
        </p>
      </div>
    </>
  );
}
