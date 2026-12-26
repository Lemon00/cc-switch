import { APP_DISPLAY_NAME } from "@/components/shell/AppGlyph";
import type { AppId } from "@/lib/api";
import type { RequestLog } from "@/types/usage";
import type { TFunction } from "i18next";
/**
 * 后端给会话日志导入的用量返回的占位供应商名（`database/usage.rs` 的
 * `provider_name_coalesce`）。`providerName` 始终是统计分组与筛选的规范取值，
 * 原样回传后端精确匹配，所以只在显示时翻译，不能改动传给后端的值。
 * 代理归因出的具体供应商放在 `RequestLog.attributedProviderName`，只用于展示参考。
 */
const SESSION_PROVIDERS = new Map<string, { id: string; app: AppId }>([
  ["Claude (Session)", { id: "_session", app: "claude" }],
  ["Codex (Session)", { id: "_codex_session", app: "codex" }],
  ["OpenCode (Session)", { id: "_opencode_session", app: "opencode" }],
  ["Antigravity (Session)", { id: "_agy_session", app: "agy" }],
  ["DeepSeek Harness (Session)", { id: "_dsh_session", app: "dsh" }],
  ["DeepSeek Harness (OAuth)", { id: "_dsh_account_session", app: "dsh" }],
]);
export function isSessionProvider(id: string, name: string | undefined) {
  return !!name && SESSION_PROVIDERS.get(name)?.id === id;
}
export interface UsageProviderLabel {
  label: string;
  /** 旁边已经有「应用」列时用的短名：会话日志占位名省掉应用名，其余同 label */
  shortLabel: string;
  /** 会话日志占位名才有：说明为什么分不出具体供应商 */
  hint?: string;
}
/** 用量面板里供应商名的显示文案；空名显示「未知供应商」。 */
export function getUsageProviderLabel(
  name: string | undefined,
  t: TFunction,
  providerId?: string,
): UsageProviderLabel {
  if (!name) {
    const label = t("usage.unknownProvider");
    return { label, shortLabel: label };
  }
  const session = SESSION_PROVIDERS.get(name);
  if (!session || (providerId !== undefined && session.id !== providerId))
    return { label: name, shortLabel: name };
  const appName = APP_DISPLAY_NAME[session.app];
  if (session.id === "_dsh_account_session") {
    return {
      label: t("usage.sessionAccountProvider.label", {
        app: appName,
      }),
      shortLabel: t("usage.sessionAccountProvider.short"),
      hint: t("usage.sessionAccountProvider.hint"),
    };
  }
  return {
    label: t("usage.sessionProvider.label", { app: appName }),
    shortLabel: t("usage.sessionProvider.short"),
    hint: t("usage.sessionProvider.hint"),
  };
}
/** The reference is a real provider name. Only translate the grouping value. */
export function getRequestProviderLabel(
  request: Pick<
    RequestLog,
    "providerId" | "providerName" | "attributedProviderName"
  >,
  t: TFunction,
): UsageProviderLabel {
  const group = getUsageProviderLabel(
    request.providerName,
    t,
    request.providerId,
  );
  const name = request.attributedProviderName;
  return name ? { label: name, shortLabel: name, hint: group.label } : group;
}
/** 悬停提示：名字本身（截断时看全名），会话日志占位名再附上说明。 */
export function usageProviderTitle({
  label,
  hint,
}: Pick<UsageProviderLabel, "label" | "hint">) {
  return hint ? `${label}\n${hint}` : label;
}
