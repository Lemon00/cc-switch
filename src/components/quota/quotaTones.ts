import type { QuotaTone } from "./quotaRules";

/** 沿用 v3 的绿 / 橙 / 红：全灰时几档额度看不出差别（用户反馈） */
export const TONE_TEXT: Record<QuotaTone, string> = {
  normal: "text-green-600 dark:text-green-400",
  muted: "text-fg-3",
  warning: "text-orange-500 dark:text-orange-400",
  danger: "text-red-500 dark:text-red-400",
  plain: "",
};
export const TONE_FILL: Record<QuotaTone, string> = {
  normal: "bg-chart-1",
  muted: "bg-chart-1",
  warning: "bg-warning",
  danger: "bg-danger",
  plain: "bg-chart-1",
};
