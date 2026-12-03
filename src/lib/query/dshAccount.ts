import { dshApi } from "@/lib/api/dsh";
import { useQuery, type QueryClient } from "@tanstack/react-query";
import { resetQueriesAfterIdentityChange } from "./invalidation";

/** 授权中心和两个 DeepSeek Harness 供应商页共用一份查询：登录本来就是 Web / Desktop 共用的 */
export const DSH_ACCOUNT_STATUS_KEY = ["dsh-account-status"] as const;
export function useDshAccountStatus(enabled = true) {
  return useQuery({
    queryKey: DSH_ACCOUNT_STATUS_KEY,
    queryFn: dshApi.accountStatus,
    staleTime: 60000,
    enabled,
  });
}
/** Login changed locally. Never retain the prior profile/wallet on a failed read. */
export const resetDshAccountStatus = (client: QueryClient) =>
  resetQueriesAfterIdentityChange(client, [DSH_ACCOUNT_STATUS_KEY]);
