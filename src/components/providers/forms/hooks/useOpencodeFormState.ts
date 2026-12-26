import { getOpencodeProviderDeclaration } from "@/lib/providerConfig";
import { isPlainObject } from "@/lib/requestOverrides";
import type { OpenCodeModel, OpenCodeProviderConfig } from "@/types";
import { useCallback, useState } from "react";
import {
  OPENCODE_DEFAULT_CONFIG,
  OPENCODE_DEFAULT_PACKAGE,
  OPENCODE_HEADER_DRAFT_PREFIX,
  mergeOpencodeExtraOptionRows,
  parseOpencodeConfig,
  toOpencodeExtraOptions,
} from "../helpers/opencodeFormUtils";
// V2 声明和 SDK 选项各自保留原来的位置。两者并存时编辑原生请求头。
function providerHeaders(config?: OpenCodeProviderConfig | null) {
  const headers = config?.headers ?? config?.settings?.headers;
  return isPlainObject(headers) ? headers : {};
}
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
  handleOpencodeJsonChange: (text: string) => void;
  rawRevision: number;
  opencodePackage: string;
  opencodeApiKey: string;
  opencodeBaseUrl: string;
  opencodeHeaders: Record<string, string>;
  opencodeModels: Record<string, OpenCodeModel>;
  opencodeExtraOptions: Record<string, string>;
  handleOpencodePackageChange: (packageName: string) => void;
  handleOpencodeApiKeyChange: (apiKey: string) => void;
  handleOpencodeBaseUrlChange: (baseUrl: string) => void;
  handleOpencodeHeadersChange: (headers: Record<string, string>) => void;
  handleOpencodeModelsChange: (models: Record<string, OpenCodeModel>) => void;
  handleOpencodeExtraOptionsChange: (options: Record<string, string>) => void;
  resetOpencodeState: (config?: OpenCodeProviderConfig) => void;
}
export function useOpencodeFormState({
  initialData,
  appId,
  providerId,
  onSettingsConfigChange,
  getSettingsConfig,
}: UseOpencodeFormStateParams): OpencodeFormState {
  const initialOpencodeConfig =
    appId === "opencode"
      ? parseOpencodeConfig(initialData?.settingsConfig, providerId)
      : null;
  const initialOpencodeOptions = initialOpencodeConfig?.settings || {};
  const [opencodeProviderKey, setProviderKey] = useState<string>(() => {
    if (appId !== "opencode") return "";
    return providerId || "";
  });
  const [opencodePackage, setOpencodePackage] = useState<string>(() => {
    if (appId !== "opencode") return OPENCODE_DEFAULT_PACKAGE;
    return initialOpencodeConfig?.package ?? OPENCODE_DEFAULT_PACKAGE;
  });
  const [opencodeApiKey, setOpencodeApiKey] = useState<string>(() => {
    if (appId !== "opencode") return "";
    const value = initialOpencodeOptions.apiKey;
    return typeof value === "string" ? value : "";
  });
  const [opencodeBaseUrl, setOpencodeBaseUrl] = useState<string>(() => {
    if (appId !== "opencode") return "";
    const value = initialOpencodeOptions.baseURL;
    return typeof value === "string" ? value : "";
  });
  const [opencodeHeaders, setOpencodeHeaders] = useState<
    Record<string, string>
  >(() => providerHeaders(initialOpencodeConfig));
  const [opencodeModels, setOpencodeModels] = useState<
    Record<string, OpenCodeModel>
  >(() => {
    if (appId !== "opencode") return {};
    return initialOpencodeConfig?.models || {};
  });
  const [opencodeExtraOptions, setOpencodeExtraOptions] = useState<
    Record<string, string>
  >(() => {
    if (appId !== "opencode") return {};
    return toOpencodeExtraOptions(initialOpencodeOptions);
  });
  const updateOpencodeSettings = useCallback(
    (updater: (config: Record<string, any>) => void) => {
      try {
        const config = JSON.parse(
          getSettingsConfig() || OPENCODE_DEFAULT_CONFIG,
        ) as Record<string, any>;
        const declaration = getOpencodeProviderDeclaration(
          config,
          opencodeProviderKey,
        );
        if (!declaration) return;
        updater(declaration);
        onSettingsConfigChange(JSON.stringify(config, null, 2));
      } catch {}
    },
    [getSettingsConfig, onSettingsConfigChange, opencodeProviderKey],
  );
  const handleOpencodePackageChange = useCallback(
    (packageName: string) => {
      setOpencodePackage(packageName);
      updateOpencodeSettings((config) => {
        config.package = packageName;
      });
    },
    [updateOpencodeSettings],
  );
  const handleOpencodeApiKeyChange = useCallback(
    (apiKey: string) => {
      setOpencodeApiKey(apiKey);
      updateOpencodeSettings((config) => {
        if (!config.settings) config.settings = {};
        config.settings.apiKey = apiKey;
      });
    },
    [updateOpencodeSettings],
  );
  const handleOpencodeBaseUrlChange = useCallback(
    (baseUrl: string) => {
      setOpencodeBaseUrl(baseUrl);
      updateOpencodeSettings((config) => {
        if (!config.settings) config.settings = {};
        config.settings.baseURL = baseUrl.trim().replace(/\/+$/, "");
      });
    },
    [updateOpencodeSettings],
  );
  const handleOpencodeHeadersChange = useCallback(
    (headers: Record<string, string>) => {
      setOpencodeHeaders(headers);
      updateOpencodeSettings((config) => {
        const native = isPlainObject(config.headers);
        const owner = native ? config : (config.settings ??= {});
        const nextHeaders: Record<string, string> = {};
        for (const [key, value] of Object.entries(headers)) {
          const trimmedKey = key.trim();
          if (trimmedKey && !key.startsWith(OPENCODE_HEADER_DRAFT_PREFIX)) {
            nextHeaders[trimmedKey] = value;
          }
        }
        if (native || Object.keys(nextHeaders).length > 0) {
          owner.headers = nextHeaders;
        } else {
          delete owner.headers;
        }
      });
    },
    [updateOpencodeSettings],
  );
  const handleOpencodeModelsChange = useCallback(
    (models: Record<string, OpenCodeModel>) => {
      setOpencodeModels(models);
      updateOpencodeSettings((config) => {
        config.models = models;
      });
    },
    [updateOpencodeSettings],
  );
  const handleOpencodeExtraOptionsChange = useCallback(
    (options: Record<string, string>) => {
      setOpencodeExtraOptions(options);
      updateOpencodeSettings((config) => {
        if (!config.settings) config.settings = {};
        mergeOpencodeExtraOptionRows(config.settings, options);
      });
    },
    [updateOpencodeSettings],
  );
  const [rawRevision, setRawRevision] = useState(0);
  const loadFields = useCallback((config?: OpenCodeProviderConfig) => {
    setOpencodePackage(config?.package ?? OPENCODE_DEFAULT_PACKAGE);
    const { baseURL, apiKey } = config?.settings ?? {};
    setOpencodeBaseUrl(typeof baseURL === "string" ? baseURL : "");
    setOpencodeApiKey(typeof apiKey === "string" ? apiKey : "");
    setOpencodeHeaders(providerHeaders(config));
    setOpencodeModels(isPlainObject(config?.models) ? config.models : {});
    setOpencodeExtraOptions(toOpencodeExtraOptions(config?.settings || {}));
    setRawRevision((revision) => revision + 1);
  }, []);
  const resetOpencodeState = (config?: OpenCodeProviderConfig) => {
    setProviderKey("");
    loadFields(config);
  };
  const loadDeclaration = (text: string, key: string, previousKey?: string) => {
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      return;
    }
    const declaration = getOpencodeProviderDeclaration(parsed, key);
    if (!declaration) return;
    // 同一个片段改名时保留尚未写入 JSON 的模型草稿。
    if (
      previousKey !== undefined &&
      declaration === getOpencodeProviderDeclaration(parsed, previousKey)
    )
      return;
    loadFields(parseOpencodeConfig(declaration));
  };
  const handleOpencodeJsonChange = (text: string) => {
    if (text === getSettingsConfig()) return;
    onSettingsConfigChange(text);
    loadDeclaration(text, opencodeProviderKey);
  };
  const setOpencodeProviderKey = (key: string) => {
    setProviderKey(key);
    // 整份配置可以先粘贴再填写供应商标识。
    loadDeclaration(getSettingsConfig(), key, opencodeProviderKey);
  };
  return {
    opencodeProviderKey,
    setOpencodeProviderKey,
    handleOpencodeJsonChange,
    rawRevision,
    opencodePackage,
    opencodeApiKey,
    opencodeBaseUrl,
    opencodeHeaders,
    opencodeModels,
    opencodeExtraOptions,
    handleOpencodePackageChange,
    handleOpencodeApiKeyChange,
    handleOpencodeBaseUrlChange,
    handleOpencodeHeadersChange,
    handleOpencodeModelsChange,
    handleOpencodeExtraOptionsChange,
    resetOpencodeState,
  };
}
