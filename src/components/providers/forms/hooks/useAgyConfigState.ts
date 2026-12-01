import { useCallback, useEffect, useState } from "react";
interface UseAgyConfigStateProps {
  preferConfigModel?: boolean;
  initialData?: {
    settingsConfig?: Record<string, unknown>;
  };
}
/**
 * 管理 Agy 配置状态
 * Agy 配置包含两部分：env (环境变量) 和 config (扩展配置 JSON)
 */
export function useAgyConfigState({
  initialData,
  preferConfigModel = false,
}: UseAgyConfigStateProps) {
  const [agyEnv, setAgyEnvState] = useState("");
  const [agyConfig, setAgyConfigState] = useState("");
  const [agyApiKey, setAgyApiKey] = useState("");
  const [agyBaseUrl, setAgyBaseUrl] = useState("");
  const [agyModel, setAgyModel] = useState("");
  const [envError, setEnvError] = useState("");
  const [configError, setConfigError] = useState("");
  // 将 JSON env 对象转换为 .env 格式字符串
  // 保留所有环境变量，已知 key 优先显示
  const envObjToString = useCallback(
    (envObj: Record<string, unknown>): string => {
      const priorityKeys = [
        "GOOGLE_GEMINI_BASE_URL",
        "GEMINI_API_KEY",
        "GEMINI_MODEL",
      ];
      const lines: string[] = [];
      const addedKeys = new Set<string>();
      // 先添加已知 key（按顺序）
      for (const key of priorityKeys) {
        if (typeof envObj[key] === "string" && envObj[key]) {
          lines.push(`${key}=${envObj[key]}`);
          addedKeys.add(key);
        }
      }
      // 再添加其他自定义 key（保留用户添加的环境变量）
      for (const [key, value] of Object.entries(envObj)) {
        if (!addedKeys.has(key) && typeof value === "string") {
          lines.push(`${key}=${value}`);
        }
      }
      return lines.join("\n");
    },
    [],
  );
  // 将 .env 格式字符串转换为 JSON env 对象
  const envStringToObj = useCallback(
    (envString: string): Record<string, string> => {
      const env: Record<string, string> = {};
      const lines = envString.split("\n");
      lines.forEach((line) => {
        const trimmed = line.trim();
        if (!trimmed || trimmed.startsWith("#")) return;
        const equalIndex = trimmed.indexOf("=");
        if (equalIndex > 0) {
          const key = trimmed.substring(0, equalIndex).trim();
          const value = trimmed.substring(equalIndex + 1).trim();
          env[key] = value;
        }
      });
      return env;
    },
    [],
  );
  // 初始化 Agy 配置（编辑模式）
  useEffect(() => {
    if (!initialData) return;
    const config = initialData.settingsConfig;
    if (typeof config === "object" && config !== null) {
      // 设置 env
      const env = (config as any).env || {};
      setAgyEnvState(envObjToString(env));
      // 设置 config
      const configObj = (config as any).config || {};
      setAgyConfigState(JSON.stringify(configObj, null, 2));
      // 提取 API Key、Base URL 和 Model
      if (typeof env.GEMINI_API_KEY === "string") {
        setAgyApiKey(env.GEMINI_API_KEY);
      }
      if (typeof env.GOOGLE_GEMINI_BASE_URL === "string") {
        setAgyBaseUrl(env.GOOGLE_GEMINI_BASE_URL);
      }
      if (typeof env.GEMINI_MODEL === "string") {
        setAgyModel(env.GEMINI_MODEL);
      }
    }
  }, [initialData, envObjToString]);
  // 从 agyEnv 中提取并同步 API Key、Base URL 和 Model
  useEffect(() => {
    const envObj = envStringToObj(agyEnv);
    const extractedKey = envObj.GEMINI_API_KEY || "";
    const extractedBaseUrl = envObj.GOOGLE_GEMINI_BASE_URL || "";
    let extractedModel = envObj.GEMINI_MODEL || "";
    if (preferConfigModel) {
      try {
        const config = JSON.parse(agyConfig || "{}");
        if (typeof config.model?.name === "string") {
          extractedModel = config.model.name;
        }
      } catch {
        // Keep the last valid model while the JSON editor contains an incomplete draft.
        extractedModel = agyModel;
      }
    }
    if (extractedKey !== agyApiKey) {
      setAgyApiKey(extractedKey);
    }
    if (extractedBaseUrl !== agyBaseUrl) {
      setAgyBaseUrl(extractedBaseUrl);
    }
    if (extractedModel !== agyModel) {
      setAgyModel(extractedModel);
    }
  }, [
    agyEnv,
    agyConfig,
    preferConfigModel,
    envStringToObj,
    agyApiKey,
    agyBaseUrl,
    agyModel,
  ]);
  // 验证 Agy Config JSON
  const validateAgyConfig = useCallback((value: string): string => {
    if (!value.trim()) return ""; // 空值允许
    try {
      const parsed = JSON.parse(value);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return "";
      }
      return "Config must be a JSON object";
    } catch {
      return "Invalid JSON format";
    }
  }, []);
  // 设置 env
  const setAgyEnv = useCallback((value: string) => {
    setAgyEnvState(value);
    // .env 格式较宽松，不做严格校验
    setEnvError("");
  }, []);
  // 设置 config (支持函数更新)
  const setAgyConfig = useCallback(
    (value: string | ((prev: string) => string)) => {
      const newValue = typeof value === "function" ? value(agyConfig) : value;
      setAgyConfigState(newValue);
      setConfigError(validateAgyConfig(newValue));
    },
    [agyConfig, validateAgyConfig],
  );
  // 处理 Agy API Key 输入并写回 env
  const handleAgyApiKeyChange = useCallback(
    (key: string) => {
      const trimmed = key.trim();
      setAgyApiKey(trimmed);
      const envObj = envStringToObj(agyEnv);
      envObj.GEMINI_API_KEY = trimmed;
      const newEnv = envObjToString(envObj);
      setAgyEnv(newEnv);
    },
    [agyEnv, envStringToObj, envObjToString, setAgyEnv],
  );
  // 处理 Agy Base URL 变化
  const handleAgyBaseUrlChange = useCallback(
    (url: string) => {
      const sanitized = url.trim().replace(/\/+$/, "");
      setAgyBaseUrl(sanitized);
      const envObj = envStringToObj(agyEnv);
      envObj.GOOGLE_GEMINI_BASE_URL = sanitized;
      const newEnv = envObjToString(envObj);
      setAgyEnv(newEnv);
    },
    [agyEnv, envStringToObj, envObjToString, setAgyEnv],
  );
  // 处理 Agy Model 变化
  const handleAgyModelChange = useCallback(
    (model: string) => {
      const trimmed = model.trim();
      setAgyModel(trimmed);
      const envObj = envStringToObj(agyEnv);
      envObj.GEMINI_MODEL = trimmed;
      const newEnv = envObjToString(envObj);
      setAgyEnv(newEnv);
      if (preferConfigModel) {
        try {
          const config = JSON.parse(agyConfig || "{}");
          config.model = { ...config.model, name: trimmed };
          setAgyConfig(JSON.stringify(config, null, 2));
        } catch {
          // Do not discard an invalid user JSON draft; submission remains blocked.
        }
      }
    },
    [
      agyEnv,
      agyConfig,
      preferConfigModel,
      envStringToObj,
      envObjToString,
      setAgyEnv,
      setAgyConfig,
    ],
  );
  // 处理 env 变化
  const handleAgyEnvChange = useCallback(
    (value: string) => {
      setAgyEnv(value);
    },
    [setAgyEnv],
  );
  // 处理 config 变化
  const handleAgyConfigChange = useCallback(
    (value: string) => {
      setAgyConfig(value);
    },
    [setAgyConfig],
  );
  // 重置配置（用于预设切换）
  const resetAgyConfig = useCallback(
    (env: Record<string, unknown>, config: Record<string, unknown>) => {
      const envString = envObjToString(env);
      const configString = JSON.stringify(config, null, 2);
      setAgyEnv(envString);
      setAgyConfig(configString);
      // 提取 API Key、Base URL 和 Model
      if (typeof env.GEMINI_API_KEY === "string") {
        setAgyApiKey(env.GEMINI_API_KEY);
      } else {
        setAgyApiKey("");
      }
      if (typeof env.GOOGLE_GEMINI_BASE_URL === "string") {
        setAgyBaseUrl(env.GOOGLE_GEMINI_BASE_URL);
      } else {
        setAgyBaseUrl("");
      }
      if (typeof env.GEMINI_MODEL === "string") {
        setAgyModel(env.GEMINI_MODEL);
      } else {
        setAgyModel("");
      }
    },
    [envObjToString, setAgyEnv, setAgyConfig],
  );
  return {
    agyEnv,
    agyConfig,
    agyApiKey,
    agyBaseUrl,
    agyModel,
    envError,
    configError,
    setAgyEnv,
    setAgyConfig,
    handleAgyApiKeyChange,
    handleAgyBaseUrlChange,
    handleAgyModelChange,
    handleAgyEnvChange,
    handleAgyConfigChange,
    resetAgyConfig,
    envStringToObj,
    envObjToString,
  };
}
