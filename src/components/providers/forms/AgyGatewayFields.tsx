import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { Download, Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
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
import { ModelDropdown } from "./shared";

/** 没填地址的 Key 卡走 Google 自己的 Gemini API（同后端 `GOOGLE_GEMINI_API_URL`） */
const GOOGLE_GEMINI_API_URL = "https://generativelanguage.googleapis.com";

export type AgyWireProtocol = "genai" | "openai";

/**
 * 供应商行 `gateway` 对象的表单草稿。表单不管的键（`customHeaders` 等）原样放在 `rest`，
 * 保存时写回，不因为编辑一次就丢掉。
 */
export interface AgyGatewayDraft {
  wireProtocol: AgyWireProtocol;
  /** 逗号分隔的模型 ID，第一个是默认模型 */
  models: string;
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
    models: ids.join(", "),
    caCertPath: typeof caCertPath === "string" ? caCertPath : "",
    rest,
  };
}

function modelIds(text: string): string[] {
  const ids: string[] = [];
  for (const part of text.split(",")) {
    const id = part.trim();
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
  const ids = modelIds(draft.models);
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

  // 下拉里选一个就追加到列表末尾，已有的不重复加
  const addModel = (id: string) => {
    const ids = modelIds(value.models);
    if (!ids.includes(id)) ids.push(id);
    onChange({ ...value, models: ids.join(", ") });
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

      <div className="space-y-2">
        <div className="flex items-center justify-between">
          <Label htmlFor="agy-models">{t("provider.form.agy.models")}</Label>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={handleFetch}
            disabled={isFetching}
            className="h-7 gap-1"
          >
            {isFetching ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Download className="h-3.5 w-3.5" />
            )}
            {t("providerForm.fetchModels")}
          </Button>
        </div>
        <div className="flex gap-1">
          <Input
            id="agy-models"
            type="text"
            value={value.models}
            onChange={(e) => onChange({ ...value, models: e.target.value })}
            placeholder="gemini-3.6-pro, gemini-3.6-flash"
            autoComplete="off"
            className="flex-1"
          />
          {fetchedModels.length > 0 && (
            <ModelDropdown models={fetchedModels} onSelect={addModel} />
          )}
        </div>
        <p className="text-caption text-fg-2">
          {t("provider.form.agy.modelsHelp")}
        </p>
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
