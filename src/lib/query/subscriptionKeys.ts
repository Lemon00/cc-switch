import type { AppId } from "@/lib/api/types";

export const subscriptionKeys = {
  all: ["subscription"] as const,
  quota: (appId: AppId) => [...subscriptionKeys.all, "quota", appId] as const,
};

/** Data derived from a native login has a different lifetime from a bound account. */
export function nativeIdentityQueryKeys(appId: AppId) {
  const keys: (readonly string[])[] = [subscriptionKeys.quota(appId)];
  if (appId === "codex") keys.push(["codex_oauth", "quota", "default"]);
  if (appId === "agy") keys.push(["agy_oauth", "quota", "default"]);
  if (appId === "claude") keys.push(["claude_official", "default_plan"]);
  return keys;
}
