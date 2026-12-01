import type { CodexCatalogModel, CodexChatReasoning } from "@/types";
import { normalizeEnabledCodexChatEffortParam } from "./codexChatReasoning";
export const normalizeCodexCatalogModelsForSave = (
  models: CodexCatalogModel[],
): CodexCatalogModel[] => {
  const seen = new Set<string>();
  const normalized: CodexCatalogModel[] = [];
  for (const item of models) {
    const model = item.model.trim();
    if (!model || seen.has(model)) continue;
    seen.add(model);
    const displayName = item.displayName?.trim();
    const rawContextWindow = String(item.contextWindow ?? "").replace(
      /[^\d]/g,
      "",
    );
    const contextWindow = rawContextWindow
      ? Number.parseInt(rawContextWindow, 10)
      : undefined;
    const inputModalities = item.inputModalities?.filter(
      (m) => typeof m === "string" && m.trim(),
    );
    const baseInstructions = item.baseInstructions?.trim();
    const reasoningLevels = item.reasoningLevels
      ?.filter((level) => typeof level === "string" && level.trim())
      .map((level) => level.trim());
    const defaultReasoningLevel = item.defaultReasoningLevel?.trim();
    normalized.push({
      model,
      ...(displayName ? { displayName } : {}),
      ...(contextWindow && contextWindow > 0 ? { contextWindow } : {}),
      // Native Responses profile overrides (ignored by the chat/proxy profile).
      ...(typeof item.supportsParallelToolCalls === "boolean"
        ? { supportsParallelToolCalls: item.supportsParallelToolCalls }
        : {}),
      ...(inputModalities && inputModalities.length > 0
        ? { inputModalities }
        : {}),
      ...(baseInstructions ? { baseInstructions } : {}),
      ...(reasoningLevels && reasoningLevels.length > 0
        ? { reasoningLevels }
        : {}),
      ...(defaultReasoningLevel ? { defaultReasoningLevel } : {}),
    });
  }
  return normalized;
};
export const normalizeCodexChatReasoningForSave = (
  value?: CodexChatReasoning,
): CodexChatReasoning | undefined => {
  const supportsEffort = value?.supportsEffort === true;
  // #8970: supportsThinking 只取显式值，不再由 supportsEffort 派生，
  // 否则“只透传 reasoning_effort、不注入 thinking”在保存时会被改回 thinking。
  const supportsThinking = value?.supportsThinking === true;
  const hasExplicitConfig = value && Object.keys(value).length > 0;
  if (!supportsThinking && !supportsEffort) {
    return hasExplicitConfig
      ? {
          supportsThinking: false,
          supportsEffort: false,
          thinkingParam: "none",
          effortParam: "none",
          outputFormat: value?.outputFormat ?? "auto",
        }
      : undefined;
  }
  return {
    supportsThinking,
    supportsEffort,
    // 只透传 reasoning_effort 的上游：supportsThinking=false 必须显式写
    // thinkingParam="none"，否则预设/导入卡里残留的 "thinking" 会让后端继续注入
    // thinking 字段，界面上「支持思考模式」显示为关却关不掉（#8970）。
    // supportsThinking=true 时保留显式值（含 "none"：后端 none 优先，是合法的
    // effort-only 组合），只在缺省时补 "thinking"。
    thinkingParam: !supportsThinking
      ? "none"
      : value?.thinkingParam || "thinking",
    effortParam: supportsEffort
      ? normalizeEnabledCodexChatEffortParam(value?.effortParam)
      : "none",
    effortValueMode: supportsEffort
      ? (value?.effortValueMode ?? "passthrough")
      : undefined,
    outputFormat: value?.outputFormat ?? "auto",
  };
};
