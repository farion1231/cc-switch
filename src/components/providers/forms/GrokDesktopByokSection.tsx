import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "@/lib/toast";
import { authApi } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { extractErrorMessage } from "@/utils/errorUtils";
import type { GrokDesktopByokConfig } from "@/types";

export const EMPTY_GROK_DESKTOP_BYOK: GrokDesktopByokConfig = {
  openAIKey: "",
  claudeKey: "",
  googleKey: "",
  useOpenAIKey: false,
  useClaudeKey: false,
  useGoogleKey: false,
  openAIBaseUrl: null,
  useAzure: false,
  azureBaseUrl: "",
  azureDeployment: "",
  azureApiKey: "",
  useBedrock: false,
  bedrockRegion: "",
  bedrockAccessKey: "",
  bedrockSecretKey: "",
  teamBedrock: false,
  customModels: [],
};

export function parseCustomModelsList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\n,]/)) {
    const trimmed = part.trim();
    if (trimmed && !seen.has(trimmed)) {
      seen.add(trimmed);
      out.push(trimmed);
    }
  }
  return out;
}

interface GrokDesktopByokSectionProps {
  isOfficial: boolean;
  syncEnabled: boolean;
  onSyncEnabledChange: (enabled: boolean) => void;
  useExplicit: boolean;
  onUseExplicitChange: (explicit: boolean) => void;
  config: GrokDesktopByokConfig;
  onConfigChange: (next: GrokDesktopByokConfig) => void;
  modelsText: string;
  onModelsTextChange: (next: string) => void;
  autoMappedConfig?: GrokDesktopByokConfig | null;
  hasEnvKeyOnly?: boolean;
}

export function GrokDesktopByokSection({
  isOfficial,
  syncEnabled,
  onSyncEnabledChange,
  useExplicit,
  onUseExplicitChange,
  config,
  onConfigChange,
  modelsText,
  onModelsTextChange,
  autoMappedConfig,
  hasEnvKeyOnly = false,
}: GrokDesktopByokSectionProps) {
  const { t } = useTranslation();
  const [loadingLive, setLoadingLive] = useState(false);
  const [savingLive, setSavingLive] = useState(false);
  const [sealedLoaded, setSealedLoaded] = useState(false);

  const patch = (partial: Partial<GrokDesktopByokConfig>) =>
    onConfigChange({ ...config, ...partial });

  const buildPayload = (): GrokDesktopByokConfig => ({
    ...config,
    openAIBaseUrl: config.openAIBaseUrl?.trim() || null,
    customModels: parseCustomModelsList(modelsText),
  });

  const missingExplicitFields = (() => {
    const missing: string[] = [];
    if (config.useOpenAIKey && !config.openAIKey.trim()) {
      missing.push("OpenAI");
    }
    if (config.useClaudeKey && !config.claudeKey.trim()) {
      missing.push("Claude");
    }
    if (config.useGoogleKey && !config.googleKey.trim()) {
      missing.push("Google");
    }
    if (
      config.useAzure &&
      (!config.azureBaseUrl.trim() ||
        !config.azureDeployment.trim() ||
        !config.azureApiKey.trim())
    ) {
      missing.push("Azure");
    }
    if (
      config.useBedrock &&
      !config.teamBedrock &&
      (!config.bedrockAccessKey.trim() || !config.bedrockSecretKey.trim())
    ) {
      missing.push("Bedrock");
    }
    return missing;
  })();

  const handleLoadFromDesktop = async () => {
    setLoadingLive(true);
    try {
      const live = await authApi.grokbuildDesktopGetByok();
      setSealedLoaded(Boolean(live.sealed));
      onConfigChange(live.config);
      onModelsTextChange((live.config.customModels ?? []).join(", "));
      if (live.sealed) {
        toast.info(
          t("grokBuild.desktopByok.sealedHint", {
            defaultValue:
              "已读取当前桌面端 BYOK 开关与自定义模型（本地密钥已由桌面端加密，需重新填入 API Key 后才能覆盖）。",
          }),
        );
      } else {
        toast.success(
          t("grokBuild.desktopByok.loaded", {
            defaultValue: "已从本机 Grok Build Desktop 读取 BYOK 配置",
          }),
        );
      }
    } catch (error) {
      toast.error(extractErrorMessage(error) || String(error));
    } finally {
      setLoadingLive(false);
    }
  };

  const handleSaveToDesktop = async () => {
    if (missingExplicitFields.length > 0) {
      toast.error(
        t("grokBuild.desktopByok.missingKeysError", {
          vendors: missingExplicitFields.join(" / "),
          defaultValue:
            "请先为已开启的 {{vendors}} 填入完整密钥（或关闭对应开关）后再写入 Desktop。",
        }),
      );
      return;
    }
    setSavingLive(true);
    try {
      await authApi.grokbuildDesktopSaveByok(buildPayload());
      setSealedLoaded(false);
      toast.success(
        t("grokBuild.desktopByok.saved", {
          defaultValue: "已写入本机 Grok Build Desktop BYOK 配置",
        }),
      );
    } catch (error) {
      toast.error(extractErrorMessage(error) || String(error));
    } finally {
      setSavingLive(false);
    }
  };

  const handleSaveAutoMappedToDesktop = async () => {
    if (!autoMappedConfig) {
      toast.error(
        hasEnvKeyOnly
          ? t("grokBuild.desktopByok.envKeyOnlyWarning", {
              defaultValue:
                "当前仅配置了 env_key 环境变量名，无法自动提取明文密钥；请填写 API Key 或开启下方自定义多厂商 BYOK。",
            })
          : t("grokBuild.desktopByok.autoMapIncomplete", {
              defaultValue:
                "请先完整填写上方的 API 地址、API Key 与模型后再写入 Desktop。",
            }),
      );
      return;
    }
    setSavingLive(true);
    try {
      await authApi.grokbuildDesktopSaveByok(autoMappedConfig);
      toast.success(
        t("grokBuild.desktopByok.saved", {
          defaultValue: "已写入本机 Grok Build Desktop BYOK 配置",
        }),
      );
    } catch (error) {
      toast.error(extractErrorMessage(error) || String(error));
    } finally {
      setSavingLive(false);
    }
  };

  const handleDisableDesktopByok = async () => {
    setSavingLive(true);
    try {
      const live = await authApi.grokbuildDesktopGetByok().catch(() => null);
      const base = live && !live.sealed ? live.config : EMPTY_GROK_DESKTOP_BYOK;
      await authApi.grokbuildDesktopSaveByok({
        ...base,
        useOpenAIKey: false,
        useClaudeKey: false,
        useGoogleKey: false,
        useAzure: false,
        useBedrock: false,
      });
      toast.success(
        t("grokBuild.desktopByok.disabledNow", {
          defaultValue: "已关闭本机 Grok Build Desktop BYOK 开关",
        }),
      );
    } catch (error) {
      toast.error(extractErrorMessage(error) || String(error));
    } finally {
      setSavingLive(false);
    }
  };

  return (
    <div className="space-y-3 rounded-lg border border-border bg-surface/50 p-3.5">
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0">
          <Label
            htmlFor="grokbuild-desktop-byok-sync"
            className="text-sm font-medium text-fg-1"
          >
            {t("grokBuild.desktopByok.syncLabel", {
              defaultValue: "同步 Grok Build Desktop BYOK 配置",
            })}
          </Label>
          <p className="mt-0.5 text-caption text-fg-2">
            {isOfficial
              ? t("grokBuild.desktopByok.officialHint", {
                  defaultValue:
                    "开启后，切到此官方卡时会关闭桌面端的 BYOK 开关以使用官方订阅（需先手动关闭桌面端）。",
                })
              : t("grokBuild.desktopByok.customHint", {
                  defaultValue:
                    "开启后，保存并在列表启用此卡时会同步写入桌面端 BYOK 密钥与自定义模型（也可以点下方「立即写入 Desktop」；写前需先手动关闭桌面端）。",
                })}
          </p>
        </div>
        <Switch
          id="grokbuild-desktop-byok-sync"
          checked={syncEnabled}
          onCheckedChange={onSyncEnabledChange}
        />
      </div>

      {syncEnabled && isOfficial && (
        <div className="flex items-center justify-end border-t border-border/60 pt-2.5">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={savingLive}
            onClick={() => void handleDisableDesktopByok()}
          >
            {t("grokBuild.desktopByok.disableNow", {
              defaultValue: "立即关闭 Desktop BYOK",
            })}
          </Button>
        </div>
      )}

      {syncEnabled && !isOfficial && (
        <div className="space-y-3 border-t border-border/60 pt-3">
          <div className="flex items-center justify-between gap-3">
            <div className="min-w-0">
              <Label
                htmlFor="grokbuild-desktop-byok-explicit"
                className="text-xs font-medium text-fg-1"
              >
                {t("grokBuild.desktopByok.explicitLabel", {
                  defaultValue:
                    "自定义多厂商 BYOK（OpenAI / Claude / Google / Azure / Bedrock）",
                })}
              </Label>
              <p className="text-caption text-fg-2">
                {useExplicit
                  ? t("grokBuild.desktopByok.explicitOnHint", {
                      defaultValue: "按下方填写的多厂商密钥与开关写入桌面端。",
                    })
                  : t("grokBuild.desktopByok.explicitOffHint", {
                      defaultValue:
                        "默认自动将上方的 API 地址、API Key 与模型映射为桌面端 OpenAI 兼容 BYOK。",
                    })}
              </p>
            </div>
            <Switch
              id="grokbuild-desktop-byok-explicit"
              checked={useExplicit}
              onCheckedChange={onUseExplicitChange}
            />
          </div>

          {!useExplicit && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border/70 bg-background/60 px-3 py-2">
              <div className="min-w-0 flex-1 text-caption text-fg-2">
                {autoMappedConfig ? (
                  <span className="block truncate">
                    {t("grokBuild.desktopByok.autoMapSummary", {
                      slot: autoMappedConfig.useClaudeKey
                        ? "Claude"
                        : autoMappedConfig.useGoogleKey
                          ? "Google"
                          : "OpenAI",
                      model: autoMappedConfig.customModels?.[0] ?? "-",
                      baseUrl:
                        autoMappedConfig.openAIBaseUrl ??
                        t("grokBuild.desktopByok.officialEndpoint", {
                          defaultValue: "官方默认端点",
                        }),
                      defaultValue:
                        "将自动写入 {{slot}} 通道（模型 {{model}}，端点 {{baseUrl}}）",
                    })}
                  </span>
                ) : hasEnvKeyOnly ? (
                  <span className="text-warning-text">
                    {t("grokBuild.desktopByok.envKeyOnlyWarning", {
                      defaultValue:
                        "当前仅配置了 env_key 环境变量名，无法自动提取明文密钥；请填写 API Key 或开启下方自定义多厂商 BYOK。",
                    })}
                  </span>
                ) : (
                  <span>
                    {t("grokBuild.desktopByok.autoMapIncomplete", {
                      defaultValue:
                        "请先完整填写上方的 API 地址、API Key 与模型后再写入 Desktop。",
                    })}
                  </span>
                )}
              </div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={savingLive || !autoMappedConfig}
                onClick={() => void handleSaveAutoMappedToDesktop()}
              >
                {t("grokBuild.desktopByok.saveLive", {
                  defaultValue: "立即写入 Desktop",
                })}
              </Button>
            </div>
          )}

          {useExplicit && (
            <div className="space-y-3 rounded-md border border-border/70 bg-background/60 p-3">
              {missingExplicitFields.length > 0 && (
                <p className="rounded bg-warning/10 px-2.5 py-1.5 text-caption text-warning-text">
                  {sealedLoaded
                    ? t("grokBuild.desktopByok.sealedMissingKeysWarning", {
                        vendors: missingExplicitFields.join(" / "),
                        defaultValue:
                          "本地 {{vendors}} 密钥已由桌面端加密读取为空，请重新填入密钥（或关闭对应开关）再写入 Desktop。",
                      })
                    : t("grokBuild.desktopByok.missingKeysWarning", {
                        vendors: missingExplicitFields.join(" / "),
                        defaultValue:
                          "已开启 {{vendors}} 但尚未填写完整密钥，写入 Desktop 前请先补全。",
                      })}
                </p>
              )}
              <div className="flex flex-wrap items-center justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={loadingLive}
                  onClick={() => void handleLoadFromDesktop()}
                >
                  {t("grokBuild.desktopByok.loadLive", {
                    defaultValue: "从本机 Desktop 读取",
                  })}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={savingLive}
                  onClick={() => void handleSaveToDesktop()}
                >
                  {t("grokBuild.desktopByok.saveLive", {
                    defaultValue: "立即写入 Desktop",
                  })}
                </Button>
              </div>

              {/* OpenAI / Custom Base URL */}
              <div className="space-y-2 border-t border-border/50 pt-2">
                <div className="flex items-center justify-between">
                  <Label
                    htmlFor="byok-use-openai"
                    className="text-xs font-medium"
                  >
                    {t("grokBuild.desktopByok.openaiLabel", {
                      defaultValue: "OpenAI / 兼容端点",
                    })}
                  </Label>
                  <Switch
                    id="byok-use-openai"
                    checked={config.useOpenAIKey}
                    onCheckedChange={(v) => patch({ useOpenAIKey: v })}
                  />
                </div>
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  <Input
                    aria-label="Desktop OpenAI API Key"
                    type="password"
                    placeholder="OpenAI API Key"
                    value={config.openAIKey}
                    onChange={(e) => patch({ openAIKey: e.target.value })}
                  />
                  <Input
                    aria-label="Desktop OpenAI Base URL"
                    placeholder={t(
                      "grokBuild.desktopByok.openaiBaseUrlPlaceholder",
                      {
                        defaultValue: "Base URL（留空使用官方）",
                      },
                    )}
                    value={config.openAIBaseUrl ?? ""}
                    onChange={(e) =>
                      patch({ openAIBaseUrl: e.target.value || null })
                    }
                  />
                </div>
              </div>

              {/* Anthropic Claude */}
              <div className="space-y-2 border-t border-border/50 pt-2">
                <div className="flex items-center justify-between">
                  <Label
                    htmlFor="byok-use-claude"
                    className="text-xs font-medium"
                  >
                    Anthropic Claude
                  </Label>
                  <Switch
                    id="byok-use-claude"
                    checked={config.useClaudeKey}
                    onCheckedChange={(v) => patch({ useClaudeKey: v })}
                  />
                </div>
                <Input
                  aria-label="Desktop Claude API Key"
                  type="password"
                  placeholder="Claude API Key"
                  value={config.claudeKey}
                  onChange={(e) => patch({ claudeKey: e.target.value })}
                />
              </div>

              {/* Google Gemini */}
              <div className="space-y-2 border-t border-border/50 pt-2">
                <div className="flex items-center justify-between">
                  <Label
                    htmlFor="byok-use-google"
                    className="text-xs font-medium"
                  >
                    Google Gemini
                  </Label>
                  <Switch
                    id="byok-use-google"
                    checked={config.useGoogleKey}
                    onCheckedChange={(v) => patch({ useGoogleKey: v })}
                  />
                </div>
                <Input
                  aria-label="Desktop Google API Key"
                  type="password"
                  placeholder="Google API Key"
                  value={config.googleKey}
                  onChange={(e) => patch({ googleKey: e.target.value })}
                />
              </div>

              {/* Azure OpenAI */}
              <div className="space-y-2 border-t border-border/50 pt-2">
                <div className="flex items-center justify-between">
                  <Label
                    htmlFor="byok-use-azure"
                    className="text-xs font-medium"
                  >
                    Azure OpenAI
                  </Label>
                  <Switch
                    id="byok-use-azure"
                    checked={config.useAzure}
                    onCheckedChange={(v) => patch({ useAzure: v })}
                  />
                </div>
                {config.useAzure && (
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                    <Input
                      aria-label="Desktop Azure Base URL"
                      placeholder="Azure Base URL"
                      value={config.azureBaseUrl}
                      onChange={(e) => patch({ azureBaseUrl: e.target.value })}
                    />
                    <Input
                      aria-label="Desktop Azure Deployment"
                      placeholder="Deployment"
                      value={config.azureDeployment}
                      onChange={(e) =>
                        patch({ azureDeployment: e.target.value })
                      }
                    />
                    <Input
                      aria-label="Desktop Azure API Key"
                      type="password"
                      placeholder="Azure API Key"
                      value={config.azureApiKey}
                      onChange={(e) => patch({ azureApiKey: e.target.value })}
                    />
                  </div>
                )}
              </div>

              {/* AWS Bedrock */}
              <div className="space-y-2 border-t border-border/50 pt-2">
                <div className="flex items-center justify-between">
                  <Label
                    htmlFor="byok-use-bedrock"
                    className="text-xs font-medium"
                  >
                    AWS Bedrock
                  </Label>
                  <Switch
                    id="byok-use-bedrock"
                    checked={config.useBedrock}
                    onCheckedChange={(v) => patch({ useBedrock: v })}
                  />
                </div>
                {config.useBedrock && (
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                    <Input
                      aria-label="Desktop Bedrock Region"
                      placeholder="Region (e.g. us-east-2)"
                      value={config.bedrockRegion}
                      onChange={(e) => patch({ bedrockRegion: e.target.value })}
                    />
                    <Input
                      aria-label="Desktop Bedrock Access Key"
                      placeholder="Access Key"
                      value={config.bedrockAccessKey}
                      onChange={(e) =>
                        patch({ bedrockAccessKey: e.target.value })
                      }
                    />
                    <Input
                      aria-label="Desktop Bedrock Secret Key"
                      type="password"
                      placeholder="Secret Key"
                      value={config.bedrockSecretKey}
                      onChange={(e) =>
                        patch({ bedrockSecretKey: e.target.value })
                      }
                    />
                  </div>
                )}
              </div>

              {/* Custom Models */}
              <div className="space-y-1.5 border-t border-border/50 pt-2">
                <Label
                  htmlFor="byok-custom-models"
                  className="text-xs font-medium"
                >
                  {t("grokBuild.desktopByok.customModelsLabel", {
                    defaultValue: "Desktop 自定义模型列表（逗号分隔）",
                  })}
                </Label>
                <Input
                  id="byok-custom-models"
                  placeholder={t(
                    "grokBuild.desktopByok.customModelsPlaceholder",
                    {
                      defaultValue: "例如: grok-4.7, claude-sonnet-4-6",
                    },
                  )}
                  value={modelsText}
                  onChange={(e) => onModelsTextChange(e.target.value)}
                />
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
