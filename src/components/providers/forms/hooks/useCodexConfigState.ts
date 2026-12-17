import type { CodexCatalogModel } from "@/types";
import {
  extractCodexAgentsMaxThreads,
  extractCodexAgentsString,
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexModelName,
  extractCodexMultiAgentV2Total,
  setCodexAgentsMaxThreads,
  setCodexAgentsString,
  setCodexBaseUrl as setCodexBaseUrlInConfig,
  setCodexModelName as setCodexModelNameInConfig,
} from "@/utils/providerConfigUtils";
import { normalizeTomlText } from "@/utils/textNormalization";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useReducer,
  type SetStateAction,
} from "react";
import {
  codexDraftReducer,
  createCodexFormDraft,
  validateCodexAuth,
  type CodexInitialData,
} from "../helpers/codexFormDraft";
export { mapCodexCatalogModelForForm } from "../helpers/codexFormDraft";
interface UseCodexConfigStateProps {
  initialData?: CodexInitialData;
}
// auth.json 缺 OPENAI_API_KEY 时回退到 config.toml 的 experimental_bearer_token
// (Mobile 兼容形态：保留 ChatGPT 登录态但用第三方 token)
function pickCodexApiKey(
  authObj:
    | {
        OPENAI_API_KEY?: unknown;
      }
    | null
    | undefined,
  configText: string,
): string {
  if (authObj && typeof authObj.OPENAI_API_KEY === "string") {
    const key = authObj.OPENAI_API_KEY;
    if (key) return key;
  }
  return extractCodexExperimentalBearerToken(configText) || "";
}

/** Raw auth/config buffers own the draft; fields are memoized views of those buffers. */
export function useCodexConfigState({ initialData }: UseCodexConfigStateProps) {
  const [draft, dispatch] = useReducer(
    codexDraftReducer,
    initialData,
    createCodexFormDraft,
  );
  const {
    auth: codexAuth,
    config: codexConfig,
    catalogModels: codexCatalogModels,
    autoReviewModel: codexAutoReviewModel,
    authError: codexAuthError,
  } = draft;
  const initializedFor = useRef(initialData);
  useEffect(() => {
    if (initializedFor.current === initialData) return;
    initializedFor.current = initialData;
    dispatch({ type: "load", value: initialData });
  }, [initialData]);
  const codexBaseUrl = useMemo(
    () => extractCodexBaseUrl(codexConfig) || "",
    [codexConfig],
  );
  const codexModel = useMemo(
    () => extractCodexModelName(codexConfig) || "",
    [codexConfig],
  );
  const codexApiKey = useMemo(() => {
    if (draft.apiKeyDraft !== null) return draft.apiKeyDraft;
    let auth = null;
    try {
      auth = JSON.parse(codexAuth || "{}");
    } catch {
      /* Raw editor may be incomplete. */
    }
    return pickCodexApiKey(auth, codexConfig);
  }, [codexAuth, codexConfig, draft.apiKeyDraft]);
  const getCodexAuthApiKey = useCallback((text: string): string => {
    try {
      const auth = JSON.parse(text || "{}");
      return typeof auth?.OPENAI_API_KEY === "string"
        ? auth.OPENAI_API_KEY
        : "";
    } catch {
      return "";
    }
  }, []);
  const setCodexAuth = useCallback(
    (value: string) => dispatch({ type: "auth", value }),
    [],
  );
  const setCodexConfig = useCallback(
    (value: SetStateAction<string>) => dispatch({ type: "config", value }),
    [],
  );
  const setCodexCatalogModels = useCallback(
    (value: SetStateAction<CodexCatalogModel[]>) =>
      dispatch({ type: "catalog", value }),
    [],
  );
  const setCodexAutoReviewModel = useCallback(
    (value: SetStateAction<string>) => dispatch({ type: "autoReview", value }),
    [],
  );
  const handleCodexApiKeyChange = useCallback(
    (value: string) => dispatch({ type: "apiKey", value }),
    [],
  );
  const handleCodexBaseUrlChange = useCallback(
    (url: string) => {
      const sanitized = url.trim();
      setCodexConfig((previous) =>
        setCodexBaseUrlInConfig(previous, sanitized),
      );
    },
    [setCodexConfig],
  );
  const handleCodexModelChange = useCallback(
    (model: string) => {
      const sanitized = model.replace(/[\u0000-\u001f\u007f]/g, "").trim();
      setCodexConfig((previous) =>
        setCodexModelNameInConfig(previous, sanitized),
      );
    },
    [setCodexConfig],
  );
  // 子代理的默认模型和推理强度（`[agents]` 表）：直接从 TOML 读，改动实时写回，清空则删键
  const codexSubagentModel = useMemo(
    () => extractCodexAgentsString(codexConfig, "default_subagent_model") || "",
    [codexConfig],
  );
  const codexSubagentReasoningEffort = useMemo(
    () =>
      extractCodexAgentsString(
        codexConfig,
        "default_subagent_reasoning_effort",
      ) || "",
    [codexConfig],
  );
  const handleCodexSubagentModelChange = useCallback(
    (model: string) => {
      const sanitized = model.replace(/[\u0000-\u001f\u007f]/g, "").trim();
      setCodexConfig((prev) =>
        setCodexAgentsString(prev, "default_subagent_model", sanitized),
      );
    },
    [setCodexConfig],
  );
  const handleCodexSubagentReasoningEffortChange = useCallback(
    (effort: string) => {
      setCodexConfig((prev) =>
        setCodexAgentsString(prev, "default_subagent_reasoning_effort", effort),
      );
    },
    [setCodexConfig],
  );
  // 子代理并发上限（`[agents] max_concurrent_threads_per_session`，兼容旧名 `max_threads`）：Codex 的全局设置，保存时写进 live，不随供应商切换。
  // 只收数字，清空或 0 删键，回到 Codex 默认值
  const codexAgentMaxThreads = useMemo(
    () => extractCodexAgentsMaxThreads(codexConfig)?.toString() ?? "",
    [codexConfig],
  );
  const codexMultiAgentV2Total = useMemo(
    () => extractCodexMultiAgentV2Total(codexConfig),
    [codexConfig],
  );
  const handleCodexAgentMaxThreadsChange = useCallback(
    (value: string) => {
      const digits = value.replace(/\D/g, "").slice(0, 4);
      setCodexConfig((prev) =>
        setCodexAgentsMaxThreads(prev, digits ? Number(digits) : undefined),
      );
    },
    [setCodexConfig],
  );
  const handleCodexConfigChange = useCallback(
    (value: string) => {
      setCodexConfig(normalizeTomlText(value));
    },
    [setCodexConfig],
  );
  const resetCodexConfig = useCallback(
    (
      auth: Record<string, unknown>,
      config: string,
      modelCatalogModels: CodexCatalogModel[] = [],
    ) => {
      dispatch({ type: "preset", auth, config, models: modelCatalogModels });
    },
    [],
  );
  return {
    codexAuth,
    codexConfig,
    codexApiKey,
    codexBaseUrl,
    codexModel,
    codexSubagentModel,
    codexSubagentReasoningEffort,
    codexAgentMaxThreads,
    codexMultiAgentV2Total,
    codexCatalogModels,
    codexAutoReviewModel,
    codexAuthError,
    setCodexAuth,
    setCodexConfig,
    setCodexCatalogModels,
    setCodexAutoReviewModel,
    handleCodexApiKeyChange,
    handleCodexBaseUrlChange,
    handleCodexModelChange,
    handleCodexSubagentModelChange,
    handleCodexSubagentReasoningEffortChange,
    handleCodexAgentMaxThreadsChange,
    handleCodexConfigChange,
    resetCodexConfig,
    getCodexAuthApiKey,
    validateCodexAuth,
  };
}
