import type { ManagedAuthProvider } from "@/lib/api/auth";
import type { QueryClient, QueryKey } from "@tanstack/react-query";
import {
  invalidateQueriesAfterChange,
  resetQueriesAfterIdentityChange,
} from "./invalidation";
import { nativeIdentityQueryKeys } from "./subscriptionKeys";

const authApps = {
  codex_oauth: "codex",
  agy_oauth: "agy",
  claude_official: "claude",
} as const;

/** Reconcile even partial failures: credentials may have changed before live binding failed. */
export async function refreshManagedAuthCaches(
  client: QueryClient,
  provider: ManagedAuthProvider,
  accountId?: string,
) {
  const app = authApps[provider];
  const quotaKeys: QueryKey[] = [...nativeIdentityQueryKeys(app)];
  if (accountId) {
    quotaKeys.push([provider, "quota", accountId]);
  } else {
    quotaKeys.push([provider, "quota"]);
  }
  // A new identity must not inherit a previous account's data on a failed refetch.
  // Reset also notifies mounted observers; removing active queries would detach them.
  await Promise.all([
    resetQueriesAfterIdentityChange(client, quotaKeys),
    invalidateQueriesAfterChange(client, {
      queryKey: ["managed-auth-status", provider],
    }),
    invalidateQueriesAfterChange(client, { queryKey: ["providers", app] }),
  ]);
}
