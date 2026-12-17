import type { CodexCatalogModel } from "@/types";
import { updateCodexExperimentalBearerToken } from "@/utils/providerConfigUtils";
export type CodexInitialData =
  | { settingsConfig?: Record<string, unknown> }
  | undefined;
// 目录行 load 映射（隐藏字段白名单重建）。抽成可导出的纯函数，与
// normalizeCodexCatalogModelsForSave 成对做 load→save 回环测试——
// 任一侧丢字段都会静默清空供应商的逐模型声明（reasoningLevels、
// baseInstructions 等），且 UI 无可察觉。
export const mapCodexCatalogModelForForm = (item: any): CodexCatalogModel => {
  // 隐藏字段（原生 Responses profile 用）不在行 UI 暴露，但必须 load→save
  // 原样保留，否则编辑保存 MiMo/MiniMax 等会丢官方 base_instructions、
  // 并行工具、图像模态。DB SSOT 为 camelCase、live 反解兜底可能为 snake_case，
  // 双格式兼容（与 displayName/contextWindow 一致）。
  const supportsParallelToolCalls =
    typeof item?.supportsParallelToolCalls === "boolean"
      ? item.supportsParallelToolCalls
      : typeof item?.supports_parallel_tool_calls === "boolean"
        ? item.supports_parallel_tool_calls
        : undefined;
  const inputModalities = Array.isArray(item?.inputModalities)
    ? item.inputModalities
    : Array.isArray(item?.input_modalities)
      ? item.input_modalities
      : undefined;
  const baseInstructions =
    typeof item?.baseInstructions === "string"
      ? item.baseInstructions
      : typeof item?.base_instructions === "string"
        ? item.base_instructions
        : undefined;
  const reasoningLevels = Array.isArray(item?.reasoningLevels)
    ? item.reasoningLevels
    : Array.isArray(item?.reasoning_levels)
      ? item.reasoning_levels
      : undefined;
  const defaultReasoningLevel =
    typeof item?.defaultReasoningLevel === "string"
      ? item.defaultReasoningLevel
      : typeof item?.default_reasoning_level === "string"
        ? item.default_reasoning_level
        : undefined;
  const toolMode = item?.toolMode ?? item?.tool_mode;
  return {
    ...(toolMode === "direct" || toolMode === "code_mode_only"
      ? { toolMode }
      : {}),
    model: typeof item?.model === "string" ? item.model : "",
    displayName:
      typeof item?.displayName === "string"
        ? item.displayName
        : typeof item?.display_name === "string"
          ? item.display_name
          : "",
    contextWindow:
      typeof item?.contextWindow === "string" ||
      typeof item?.contextWindow === "number"
        ? item.contextWindow
        : typeof item?.context_window === "string" ||
            typeof item?.context_window === "number"
          ? item.context_window
          : "",
    ...(supportsParallelToolCalls !== undefined
      ? { supportsParallelToolCalls }
      : {}),
    ...(inputModalities ? { inputModalities } : {}),
    ...(baseInstructions ? { baseInstructions } : {}),
    ...(reasoningLevels && reasoningLevels.length > 0
      ? { reasoningLevels }
      : {}),
    ...(defaultReasoningLevel ? { defaultReasoningLevel } : {}),
  };
};
/** 编辑已有供应商时，从它的 settingsConfig 读出表单的初始值；没有可用的配置时为 null */
function readCodexInitialState(initialData: CodexInitialData) {
  const config = initialData?.settingsConfig;
  if (typeof config !== "object" || config === null) return null;
  const configStr =
    typeof (config as any).config === "string" ? (config as any).config : "";
  const auth = (config as any).auth || {};
  const modelCatalog = (config as any).modelCatalog;
  const rawCatalogModels = Array.isArray(modelCatalog?.models)
    ? modelCatalog.models
    : [];
  return {
    config: configStr as string,
    auth: JSON.stringify(auth, null, 2),
    catalogModels: rawCatalogModels
      .map(mapCodexCatalogModelForForm)
      .filter((item: CodexCatalogModel) =>
        item.model.trim(),
      ) as CodexCatalogModel[],
    autoReviewModel:
      typeof modelCatalog?.autoReviewModel === "string"
        ? (modelCatalog.autoReviewModel.trim() as string)
        : "",
  };
}

export interface CodexFormDraft {
  auth: string;
  config: string;
  catalogModels: CodexCatalogModel[];
  autoReviewModel: string;
  authError: string;
  // Invalid raw JSON stays editable. A key edit must not replace that buffer.
  apiKeyDraft: string | null;
}
export function createCodexFormDraft(
  initialData: CodexInitialData,
): CodexFormDraft {
  return {
    ...(readCodexInitialState(initialData) ?? {
      auth: "",
      config: "",
      catalogModels: [],
      autoReviewModel: "",
    }),
    authError: "",
    apiKeyDraft: null,
  };
}
export function validateCodexAuth(value: string): string {
  if (!value.trim()) return "";
  try {
    const parsed: unknown = JSON.parse(value);
    return !parsed || typeof parsed !== "object" || Array.isArray(parsed)
      ? "Auth JSON must be an object"
      : "";
  } catch {
    return "Invalid JSON format";
  }
}
type Update<T> = T | ((previous: T) => T);
export type CodexDraftAction =
  | { type: "auth"; value: string }
  | { type: "config"; value: Update<string> }
  | { type: "apiKey"; value: string }
  | { type: "catalog"; value: Update<CodexCatalogModel[]> }
  | { type: "autoReview"; value: Update<string> }
  | { type: "load"; value: CodexInitialData }
  | {
      type: "preset";
      auth: Record<string, unknown>;
      config: string;
      models: CodexCatalogModel[];
    };
function updated<T>(previous: T, value: Update<T>): T {
  return typeof value === "function"
    ? (value as (previous: T) => T)(previous)
    : value;
}
export function codexDraftReducer(
  state: CodexFormDraft,
  action: CodexDraftAction,
): CodexFormDraft {
  switch (action.type) {
    case "auth": {
      const authError = validateCodexAuth(action.value);
      return state.auth === action.value &&
        state.authError === authError &&
        state.apiKeyDraft === null
        ? state
        : { ...state, auth: action.value, authError, apiKeyDraft: null };
    }
    case "config": {
      const config = updated(state.config, action.value);
      return config === state.config
        ? state
        : { ...state, config, apiKeyDraft: null };
    }
    case "apiKey": {
      const key = action.value.trim();
      let auth = state.auth;
      let apiKeyDraft: string | null = key;
      try {
        const parsed: unknown = JSON.parse(auth || "{}");
        if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
          (parsed as Record<string, unknown>).OPENAI_API_KEY = key;
          auth = JSON.stringify(parsed, null, 2);
          apiKeyDraft = null;
        }
      } catch {
        /* Preserve an unfinished raw auth buffer. */
      }
      const config = updateCodexExperimentalBearerToken(state.config, key);
      const authError = validateCodexAuth(auth);
      return auth === state.auth &&
        config === state.config &&
        apiKeyDraft === state.apiKeyDraft &&
        authError === state.authError
        ? state
        : { ...state, auth, config, apiKeyDraft, authError };
    }
    case "catalog": {
      const catalogModels = updated(state.catalogModels, action.value);
      return catalogModels === state.catalogModels
        ? state
        : { ...state, catalogModels };
    }
    case "autoReview": {
      const autoReviewModel = updated(state.autoReviewModel, action.value);
      return autoReviewModel === state.autoReviewModel
        ? state
        : { ...state, autoReviewModel };
    }
    case "load":
      return action.value?.settingsConfig
        ? createCodexFormDraft(action.value)
        : state;
    case "preset": {
      const auth = JSON.stringify(action.auth, null, 2);
      return {
        auth,
        config: action.config,
        catalogModels: action.models,
        autoReviewModel: "",
        authError: validateCodexAuth(auth),
        apiKeyDraft: null,
      };
    }
  }
}
