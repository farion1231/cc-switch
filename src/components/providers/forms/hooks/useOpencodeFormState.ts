import { useState, useCallback } from "react";
import type { OpenCodeModel, OpenCodeProviderConfig } from "@/types";
import { isPlainObject } from "@/lib/requestOverrides";
import {
  OPENCODE_DEFAULT_NPM,
  OPENCODE_DEFAULT_CONFIG,
  OMO_NATIVE_DEFAULT_CONFIG,
  OPENCODE_EXTRA_OPTION_DRAFT_PREFIX,
  OPENCODE_HEADER_DRAFT_PREFIX,
  mergeOpencodeExtraOptionRows,
  omoNativeApiFromNpm,
  omoNativeModelsFromOpencode,
  parseOmoNativeConfig,
  parseOpencodeConfig,
  toOpencodeExtraOptions,
} from "../helpers/opencodeFormUtils";

interface UseOpencodeFormStateParams {
  initialData?: {
    settingsConfig?: Record<string, unknown>;
  };
  appId: string;
  providerId?: string;
  onSettingsConfigChange: (config: string) => void;
  getSettingsConfig: () => string;
}

export interface OpencodeFormState {
  opencodeProviderKey: string;
  setOpencodeProviderKey: (key: string) => void;
  opencodeNpm: string;
  opencodeApiKey: string;
  opencodeBaseUrl: string;
  opencodeHeaders: Record<string, string>;
  opencodeModels: Record<string, OpenCodeModel>;
  opencodeExtraOptions: Record<string, string>;
  handleOpencodeNpmChange: (npm: string) => void;
  handleOpencodeApiKeyChange: (apiKey: string) => void;
  handleOpencodeBaseUrlChange: (baseUrl: string) => void;
  handleOpencodeHeadersChange: (headers: Record<string, string>) => void;
  handleOpencodeModelsChange: (models: Record<string, OpenCodeModel>) => void;
  handleOpencodeExtraOptionsChange: (options: Record<string, string>) => void;
  resetOpencodeState: (config?: OpenCodeProviderConfig) => void;
  resetOmoNativeState: (config?: Record<string, unknown>) => void;
  syncOpencodeStateFromConfig: (json: string) => void;
}

export function useOpencodeFormState({
  initialData,
  appId,
  providerId,
  onSettingsConfigChange,
  getSettingsConfig,
}: UseOpencodeFormStateParams): OpencodeFormState {
  const isOmoNative = appId === "omo-native";
  const usesOpencodeForm = appId === "opencode" || isOmoNative;
  const initialOpencodeConfig =
    appId === "opencode"
      ? parseOpencodeConfig(initialData?.settingsConfig)
      : isOmoNative
        ? parseOmoNativeConfig(initialData?.settingsConfig)
        : null;
  const initialOpencodeOptions = initialOpencodeConfig?.options || {};

  const [opencodeProviderKey, setOpencodeProviderKey] = useState<string>(() => {
    if (appId !== "opencode" && appId !== "omo-native") return "";
    return providerId || "";
  });

  const [opencodeNpm, setOpencodeNpm] = useState<string>(() => {
    if (!usesOpencodeForm) return OPENCODE_DEFAULT_NPM;
    return initialOpencodeConfig?.npm ?? OPENCODE_DEFAULT_NPM;
  });

  const [opencodeApiKey, setOpencodeApiKey] = useState<string>(() => {
    if (!usesOpencodeForm) return "";
    const value = initialOpencodeOptions.apiKey;
    return typeof value === "string" ? value : "";
  });

  const [opencodeBaseUrl, setOpencodeBaseUrl] = useState<string>(() => {
    if (!usesOpencodeForm) return "";
    const value = initialOpencodeOptions.baseURL;
    return typeof value === "string" ? value : "";
  });

  const [opencodeHeaders, setOpencodeHeaders] = useState<
    Record<string, string>
  >(() => {
    if (!usesOpencodeForm) return {};
    const headers = initialOpencodeOptions.headers;
    return headers && typeof headers === "object"
      ? (headers as Record<string, string>)
      : {};
  });

  const [opencodeModels, setOpencodeModels] = useState<
    Record<string, OpenCodeModel>
  >(() => {
    if (!usesOpencodeForm) return {};
    return renderableModels(initialOpencodeConfig?.models);
  });

  const [opencodeExtraOptions, setOpencodeExtraOptions] = useState<
    Record<string, string>
  >(() => {
    if (!usesOpencodeForm) return {};
    return toOpencodeExtraOptions(initialOpencodeOptions);
  });

  const updateOpencodeSettings = useCallback(
    (updater: (config: Record<string, any>) => void) => {
      try {
        const config = JSON.parse(
          getSettingsConfig() ||
            (isOmoNative ? OMO_NATIVE_DEFAULT_CONFIG : OPENCODE_DEFAULT_CONFIG),
        ) as Record<string, any>;
        updater(config);
        onSettingsConfigChange(JSON.stringify(config, null, 2));
      } catch {}
    },
    [getSettingsConfig, isOmoNative, onSettingsConfigChange],
  );

  const handleOpencodeNpmChange = useCallback(
    (npm: string) => {
      setOpencodeNpm(npm);
      updateOpencodeSettings((config) => {
        if (isOmoNative) {
          config.api = omoNativeApiFromNpm(npm);
          return;
        }
        config.npm = npm;
      });
    },
    [isOmoNative, updateOpencodeSettings],
  );

  const handleOpencodeApiKeyChange = useCallback(
    (apiKey: string) => {
      setOpencodeApiKey(apiKey);
      updateOpencodeSettings((config) => {
        if (isOmoNative) {
          if (apiKey) config.apiKey = apiKey;
          else delete config.apiKey;
          return;
        }
        if (!config.options) config.options = {};
        config.options.apiKey = apiKey;
      });
    },
    [isOmoNative, updateOpencodeSettings],
  );

  const handleOpencodeBaseUrlChange = useCallback(
    (baseUrl: string) => {
      setOpencodeBaseUrl(baseUrl);
      updateOpencodeSettings((config) => {
        if (isOmoNative) {
          const trimmed = baseUrl.trim();
          if (trimmed) config.baseUrl = trimmed;
          else delete config.baseUrl;
          return;
        }
        if (!config.options) config.options = {};
        config.options.baseURL = baseUrl.trim().replace(/\/+$/, "");
      });
    },
    [isOmoNative, updateOpencodeSettings],
  );

  const handleOpencodeHeadersChange = useCallback(
    (headers: Record<string, string>) => {
      setOpencodeHeaders(headers);
      updateOpencodeSettings((config) => {
        if (!config.options && !isOmoNative) config.options = {};

        const nextHeaders: Record<string, string> = {};
        for (const [key, value] of Object.entries(headers)) {
          const trimmedKey = key.trim();
          if (trimmedKey && !key.startsWith(OPENCODE_HEADER_DRAFT_PREFIX)) {
            nextHeaders[trimmedKey] = value;
          }
        }

        const target = isOmoNative ? config : config.options;
        if (Object.keys(nextHeaders).length > 0) {
          target.headers = nextHeaders;
        } else {
          delete target.headers;
        }
      });
    },
    [isOmoNative, updateOpencodeSettings],
  );

  const handleOpencodeModelsChange = useCallback(
    (models: Record<string, OpenCodeModel>) => {
      setOpencodeModels(models);
      updateOpencodeSettings((config) => {
        config.models = isOmoNative
          ? omoNativeModelsFromOpencode(models)
          : models;
      });
    },
    [isOmoNative, updateOpencodeSettings],
  );

  const handleOpencodeExtraOptionsChange = useCallback(
    (options: Record<string, string>) => {
      setOpencodeExtraOptions(options);
      updateOpencodeSettings((config) => {
        if (!config.options) config.options = {};
        mergeOpencodeExtraOptionRows(config.options, options);
      });
    },
    [updateOpencodeSettings],
  );

  const resetOpencodeState = useCallback((config?: OpenCodeProviderConfig) => {
    setOpencodeProviderKey("");
    setOpencodeNpm(config?.npm ?? OPENCODE_DEFAULT_NPM);
    setOpencodeBaseUrl(config?.options?.baseURL || "");
    setOpencodeApiKey(config?.options?.apiKey || "");
    setOpencodeHeaders(config?.options?.headers || {});
    setOpencodeModels(config?.models || {});
    setOpencodeExtraOptions(toOpencodeExtraOptions(config?.options || {}));
  }, []);

  const resetOmoNativeState = useCallback(
    (config?: Record<string, unknown>) => {
      const parsed = parseOmoNativeConfig(config);
      setOpencodeProviderKey("");
      setOpencodeNpm(parsed.npm);
      setOpencodeBaseUrl(parsed.options.baseURL || "");
      setOpencodeApiKey(parsed.options.apiKey || "");
      setOpencodeHeaders(parsed.options.headers || {});
      setOpencodeModels(parsed.models);
      setOpencodeExtraOptions({});
    },
    [],
  );

  // The JSON editor writes settingsConfig directly. Mirror a hand-edited or
  // pasted declaration back into the structured fields, otherwise they keep
  // showing stale values and the next structured edit (e.g. adding a model)
  // would overwrite what was pasted. A full config (`provider.<id>`) is not
  // something the structured fields can show, so it is left alone.
  const syncOpencodeStateFromConfig = useCallback((json: string) => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(json);
    } catch {
      return;
    }
    if (
      !isPlainObject(parsed) ||
      ["provider", "providers"].some((key) => key in parsed)
    ) {
      return;
    }
    const config = parseOpencodeConfig(parsed);
    const options = config.options || {};
    setOpencodeNpm(typeof config.npm === "string" ? config.npm : "");
    setOpencodeBaseUrl(
      typeof options.baseURL === "string" ? options.baseURL : "",
    );
    setOpencodeApiKey(typeof options.apiKey === "string" ? options.apiKey : "");
    // Rows still missing a key live only in the structured state.
    setOpencodeHeaders((prev) => ({
      ...(isPlainObject(options.headers)
        ? (options.headers as Record<string, string>)
        : {}),
      ...keepDraftRows(prev, OPENCODE_HEADER_DRAFT_PREFIX),
    }));
    setOpencodeModels(renderableModels(config.models));
    setOpencodeExtraOptions((prev) => ({
      ...toOpencodeExtraOptions(options),
      ...keepDraftRows(prev, OPENCODE_EXTRA_OPTION_DRAFT_PREFIX),
    }));
  }, []);

  return {
    opencodeProviderKey,
    setOpencodeProviderKey,
    opencodeNpm,
    opencodeApiKey,
    opencodeBaseUrl,
    opencodeHeaders,
    opencodeModels,
    opencodeExtraOptions,
    handleOpencodeNpmChange,
    handleOpencodeApiKeyChange,
    handleOpencodeBaseUrlChange,
    handleOpencodeHeadersChange,
    handleOpencodeModelsChange,
    handleOpencodeExtraOptionsChange,
    resetOpencodeState,
    resetOmoNativeState,
    syncOpencodeStateFromConfig,
  };
}

function keepDraftRows(
  rows: Record<string, string>,
  prefix: string,
): Record<string, string> {
  return Object.fromEntries(
    Object.entries(rows).filter(([key]) => key.startsWith(prefix)),
  );
}

// The structured editor renders each model as an object.
function renderableModels(models: unknown): Record<string, OpenCodeModel> {
  if (!isPlainObject(models)) return {};
  return Object.fromEntries(
    Object.entries(models).filter(([, model]) => isPlainObject(model)),
  ) as Record<string, OpenCodeModel>;
}
