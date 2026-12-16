import { useTranslation } from "react-i18next";
import { useEffect, useState, useCallback, useMemo, useRef } from "react";
import { ChevronDown } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { HelpTip } from "@/components/ui/help-tip";
import JsonEditor from "@/components/JsonEditor";
import type { ProviderEditorInactiveField } from "@/lib/api/providers";
import { CLAUDE_AUTO_MODE_SERVER_ENV } from "@/utils/claudeEditorOverlay";
import { InactiveFieldsPanel } from "./InactiveFieldsPanel";

/** 编辑框上方的快捷开关，顺序即显示顺序；文案在 `claudeConfig.<key>` 和 `claudeConfig.<key>Help`。 */
const QUICK_TOGGLES = [
  "hideAttribution",
  "enableToolSearch",
  "disableAutoUpgrade",
  "disableArtifact",
  "disableAutoModeServer",
] as const;

/** `advisorModel` 接受的别名；也可以填完整模型 ID。不设该键即关闭 advisor。 */
const ADVISOR_MODEL_ALIASES = ["opus", "sonnet", "fable"] as const;
const DEFAULT_ADVISOR_MODEL = "opus";

interface CommonConfigEditorProps {
  value: string;
  onChange: (value: string) => void;
  /** 行里保存着、但不随切换生效的字段；可以一键加进上方 JSON（保存后成为全局设置）。 */
  inactiveFields?: ProviderEditorInactiveField[];
  /** advisor 只在 Anthropic 官方 API 上可用；非官方登录的供应商不显示该选项。 */
  showAdvisorModel?: boolean;
}

/** 把一个字段写进 JSON 文本；解析不了就原样返回。 */
const setFieldInConfig = (
  configText: string,
  field: ProviderEditorInactiveField,
): string | null => {
  try {
    const config = JSON.parse(configText || "{}") as Record<string, unknown>;
    let target: Record<string, unknown> = config;
    for (const segment of field.path.slice(0, -1)) {
      const next = target[segment];
      if (typeof next !== "object" || next === null || Array.isArray(next)) {
        target[segment] = {};
      }
      target = target[segment] as Record<string, unknown>;
    }
    target[field.path[field.path.length - 1]] = field.value;
    return JSON.stringify(config, null, 2);
  } catch {
    return null;
  }
};

export function CommonConfigEditor({
  value,
  onChange,
  inactiveFields = [],
  showAdvisorModel = false,
}: CommonConfigEditorProps) {
  const { t } = useTranslation();
  const [isDarkMode, setIsDarkMode] = useState(false);

  useEffect(() => {
    setIsDarkMode(document.documentElement.classList.contains("dark"));

    const observer = new MutationObserver(() => {
      setIsDarkMode(document.documentElement.classList.contains("dark"));
    });

    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });

    return () => observer.disconnect();
  }, []);

  // Mirror value prop to local state so checkbox toggles and JsonEditor stay in sync
  // (parent uses form.getValues which doesn't trigger re-renders)
  const [localValue, setLocalValue] = useState(value);

  useEffect(() => {
    setLocalValue(value);
  }, [value]);

  const handleLocalChange = useCallback(
    (newValue: string) => {
      setLocalValue(newValue);
      onChange(newValue);
    },
    [onChange],
  );

  const toggleStates = useMemo(() => {
    try {
      const config = JSON.parse(localValue);
      return {
        hideAttribution:
          config?.attribution?.commit === "" &&
          config?.attribution?.pr === "" &&
          config?.attribution?.sessionUrl === false,
        enableToolSearch:
          config?.env?.ENABLE_TOOL_SEARCH === "true" ||
          config?.env?.ENABLE_TOOL_SEARCH === "1",
        disableAutoUpgrade:
          config?.env?.DISABLE_AUTOUPDATER === "1" ||
          config?.env?.DISABLE_AUTOUPDATER === 1,
        disableArtifact:
          config?.env?.CLAUDE_CODE_DISABLE_ARTIFACT === "1" ||
          config?.env?.CLAUDE_CODE_DISABLE_ARTIFACT === 1,
        disableAutoModeServer:
          config?.env?.[CLAUDE_AUTO_MODE_SERVER_ENV] === "0" ||
          config?.env?.[CLAUDE_AUTO_MODE_SERVER_ENV] === 0,
      };
    } catch {
      return {
        hideAttribution: false,
        enableToolSearch: false,
        disableAutoUpgrade: false,
        disableArtifact: false,
        disableAutoModeServer: false,
      };
    }
  }, [localValue]);

  const handleToggle = useCallback(
    (toggleKey: (typeof QUICK_TOGGLES)[number], checked: boolean) => {
      try {
        const config = JSON.parse(localValue || "{}");

        switch (toggleKey) {
          case "hideAttribution":
            if (checked) {
              config.attribution = { commit: "", pr: "", sessionUrl: false };
            } else {
              delete config.attribution;
            }
            break;
          case "enableToolSearch":
            if (!config.env) config.env = {};
            if (checked) {
              config.env.ENABLE_TOOL_SEARCH = "true";
            } else {
              delete config.env.ENABLE_TOOL_SEARCH;
              if (Object.keys(config.env).length === 0) delete config.env;
            }
            break;
          case "disableAutoUpgrade":
            if (!config.env) config.env = {};
            if (checked) {
              config.env.DISABLE_AUTOUPDATER = "1";
            } else {
              delete config.env.DISABLE_AUTOUPDATER;
              if (Object.keys(config.env).length === 0) delete config.env;
            }
            break;
          case "disableArtifact":
            // 第三方网关（如 DeepSeek）用严格 JSON Schema 校验工具定义，
            // Artifact 工具灰度中的 \p{..} 正则会让每个请求 400；
            // 该变量让 Claude Code 压根不把 Artifact 放进 tools 数组。
            if (!config.env) config.env = {};
            if (checked) {
              config.env.CLAUDE_CODE_DISABLE_ARTIFACT = "1";
            } else {
              delete config.env.CLAUDE_CODE_DISABLE_ARTIFACT;
              if (Object.keys(config.env).length === 0) delete config.env;
            }
            break;
          case "disableAutoModeServer":
            if (!config.env) config.env = {};
            if (checked) {
              config.env[CLAUDE_AUTO_MODE_SERVER_ENV] = "0";
            } else {
              delete config.env[CLAUDE_AUTO_MODE_SERVER_ENV];
              if (Object.keys(config.env).length === 0) delete config.env;
            }
            break;
        }

        handleLocalChange(JSON.stringify(config, null, 2));
      } catch {
        // Don't modify if JSON is invalid
      }
    },
    [localValue, handleLocalChange],
  );

  const advisorModel = useMemo(() => {
    try {
      const value = JSON.parse(localValue || "{}")?.advisorModel;
      return typeof value === "string" ? value : "";
    } catch {
      return "";
    }
  }, [localValue]);

  // 取消勾选后再勾上，恢复上次填的模型，而不是退回默认值。
  const lastAdvisorModel = useRef(DEFAULT_ADVISOR_MODEL);
  useEffect(() => {
    if (advisorModel.trim()) lastAdvisorModel.current = advisorModel;
  }, [advisorModel]);

  /** 写入或删除顶层 `advisorModel`：空值即删除（Claude Code 里未设置 = 关闭 advisor）。 */
  const setAdvisorModel = useCallback(
    (model: string) => {
      try {
        const config = JSON.parse(localValue || "{}");
        if (model.trim()) {
          config.advisorModel = model.trim();
        } else {
          delete config.advisorModel;
        }
        handleLocalChange(JSON.stringify(config, null, 2));
      } catch {
        // Don't modify if JSON is invalid
      }
    },
    [localValue, handleLocalChange],
  );

  const handleAddInactiveField = useCallback(
    (field: ProviderEditorInactiveField) => {
      const next = setFieldInConfig(localValue, field);
      if (next !== null) {
        handleLocalChange(next);
      }
    },
    [localValue, handleLocalChange],
  );

  const pendingInactiveFields = useMemo(() => {
    try {
      const config = JSON.parse(localValue || "{}") as Record<string, unknown>;
      return inactiveFields.filter((field) => {
        let current: unknown = config;
        for (const segment of field.path) {
          if (typeof current !== "object" || current === null) return true;
          current = (current as Record<string, unknown>)[segment];
        }
        return JSON.stringify(current) !== JSON.stringify(field.value);
      });
    } catch {
      return inactiveFields;
    }
  }, [inactiveFields, localValue]);

  return (
    <div className="space-y-2">
      <Label htmlFor="settingsConfig">{t("provider.configJson")}</Label>
      <p className="text-xs text-fg-2">
        {t("claudeConfig.keyFieldsHint", {
          defaultValue:
            "地址、Key、模型、上下文窗口和兼容开关随供应商切换；其余字段是 Claude Code 全局设置，保存后对所有供应商生效。",
        })}
      </p>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        {QUICK_TOGGLES.map((key) => (
          <span key={key} className="inline-flex items-center gap-1">
            <label className="inline-flex items-center gap-2 text-sm text-fg-2 cursor-pointer">
              <input
                type="checkbox"
                checked={toggleStates[key]}
                onChange={(e) => handleToggle(key, e.target.checked)}
                className="ui-checkbox"
              />
              <span>{t(`claudeConfig.${key}`)}</span>
            </label>
            <HelpTip title={t(`claudeConfig.${key}`)}>
              {t(`claudeConfig.${key}Help`)}
            </HelpTip>
          </span>
        ))}
        {showAdvisorModel && (
          <span className="inline-flex items-center gap-1">
            <label className="inline-flex items-center gap-2 text-sm text-fg-2 cursor-pointer">
              <input
                type="checkbox"
                checked={advisorModel.trim() !== ""}
                onChange={(e) =>
                  setAdvisorModel(
                    e.target.checked ? lastAdvisorModel.current : "",
                  )
                }
                className="ui-checkbox"
              />
              <span>{t("claudeConfig.advisorModel")}</span>
            </label>
            <HelpTip title={t("claudeConfig.advisorModel")}>
              {t("claudeConfig.advisorModelHelp")}
            </HelpTip>
            <span className="relative ml-1">
              <Input
                value={advisorModel}
                onChange={(e) => setAdvisorModel(e.target.value)}
                placeholder={DEFAULT_ADVISOR_MODEL}
                aria-label={t("claudeConfig.advisorModelInput")}
                className="h-6 w-36 pl-2 pr-6 text-sm"
              />
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <button
                    type="button"
                    aria-label={t("claudeConfig.advisorModelPresets")}
                    className="absolute inset-y-0 right-0 flex w-6 items-center justify-center text-fg-3 hover:text-fg-1"
                  >
                    <ChevronDown className="h-3.5 w-3.5" />
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="end" className="z-[200] min-w-36">
                  {ADVISOR_MODEL_ALIASES.map((alias) => (
                    <DropdownMenuItem
                      key={alias}
                      onSelect={() => setAdvisorModel(alias)}
                    >
                      {alias}
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuContent>
              </DropdownMenu>
            </span>
          </span>
        )}
      </div>
      <JsonEditor
        id="settingsConfig"
        value={localValue}
        onChange={handleLocalChange}
        ariaLabel={t("provider.configJson")}
        placeholder={`{
  "env": {
    "ANTHROPIC_BASE_URL": "https://your-api-endpoint.com",
    "ANTHROPIC_AUTH_TOKEN": "your-api-key-here"
  }
}`}
        darkMode={isDarkMode}
        rows={3}
        showValidation={true}
        language="json"
      />
      <InactiveFieldsPanel
        fields={pendingInactiveFields}
        hint={t("claudeConfig.inactiveFieldsHint", {
          defaultValue:
            "这些是旧版存进卡里的设置，现在切换不会写出去。点一下加入上方，保存后对所有供应商生效。",
        })}
        action={{
          kind: "add",
          title: t("claudeConfig.addToGlobalSettings", {
            defaultValue: "加入全局设置",
          }),
          onAdd: handleAddInactiveField,
        }}
      />
    </div>
  );
}
