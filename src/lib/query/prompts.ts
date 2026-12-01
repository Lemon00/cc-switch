import { promptsApi, type AppId } from "@/lib/api";
import { useQuery } from "@tanstack/react-query";
/**
 * 提示词页之外读提示词的地方（应用页页头的「提示词：X ›」、提示词页应用下拉里的条数）。
 * 提示词页自己的列表走 usePromptActions；写完后 invalidate `promptKeys.all`，这里跟着刷新。
 */
export const promptKeys = {
  all: ["prompts"] as const,
  list: (app: AppId) => ["prompts", "list", app] as const,
  summaries: (app: AppId) => ["prompts", "summaries", app] as const,
  location: (app: AppId) => ["prompts", "location", app] as const,
};
export const promptSummaryQueryOptions = (app: AppId) => ({
  queryKey: promptKeys.summaries(app),
  queryFn: () => promptsApi.getSummaries(app),
});
export const PROMPT_APP_IDS: AppId[] = [
  "claude",
  "codex",
  "opencode",
  "dsh",
  "agy",
];
export function usePromptFileLocationQuery(app: AppId) {
  return useQuery({
    queryKey: promptKeys.location(app),
    queryFn: () => promptsApi.getFileLocation(app),
    staleTime: 30000,
  });
}
