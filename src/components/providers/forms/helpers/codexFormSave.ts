import type { CodexCatalogModel, CodexChatReasoning } from "@/types";
import {
  normalizeEnabledCodexChatEffortParam,
  resolveCodexChatThinking,
} from "./codexChatReasoning";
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
      ...(item.toolMode === "direct" || item.toolMode === "code_mode_only"
        ? { toolMode: item.toolMode }
        : {}),
    });
  }
  return normalized;
};
export const normalizeCodexChatReasoningForSave = (
  value?: CodexChatReasoning,
): CodexChatReasoning | undefined => {
  const supportsEffort = value?.supportsEffort === true;
  const { supportsThinking, thinkingParam } = resolveCodexChatThinking(value);
  const hasExplicitConfig = value && Object.keys(value).length > 0;
  // Keep automatic provider inference when the user has not configured either switch.
  if (!hasExplicitConfig) return undefined;
  return {
    supportsThinking,
    supportsEffort,
    // Explicit false prevents injection in the proxy. Retain the selected field
    // while disabled so reopening the form and enabling it restores that dialect.
    thinkingParam:
      supportsThinking || value?.thinkingParam !== undefined
        ? thinkingParam
        : "none",
    effortParam: supportsEffort
      ? normalizeEnabledCodexChatEffortParam(value?.effortParam)
      : "none",
    effortValueMode: supportsEffort
      ? (value?.effortValueMode ?? "passthrough")
      : undefined,
    outputFormat: value?.outputFormat ?? "auto",
  };
};
