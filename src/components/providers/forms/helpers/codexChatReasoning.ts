import type {
  CodexChatEffortParam,
  CodexChatReasoning,
  CodexChatThinkingParam,
} from "@/types";

export const resolveCodexChatThinking = (value?: CodexChatReasoning) => {
  const rawParam = value?.thinkingParam?.trim().toLowerCase();
  // Match the proxy: a missing field defaults to thinking; none and unknown
  // fields send nothing. Explicit false wins over the legacy effort fallback.
  const thinkingParam: CodexChatThinkingParam =
    rawParam === undefined || rawParam === "thinking"
      ? "thinking"
      : rawParam === "enable_thinking" || rawParam === "reasoning_split"
        ? rawParam
        : "none";
  const supportsThinking =
    (value?.supportsThinking ?? value?.supportsEffort ?? false) &&
    thinkingParam !== "none";
  return { supportsThinking, thinkingParam };
};

export const normalizeEnabledCodexChatEffortParam = (
  effortParam?: string,
): CodexChatEffortParam =>
  effortParam === "reasoning.effort" ? "reasoning.effort" : "reasoning_effort";
