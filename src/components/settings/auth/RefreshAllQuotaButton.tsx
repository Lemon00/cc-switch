import { requestAgyQuotaRefresh } from "@/lib/query/subscription";
import { DSH_ACCOUNT_STATUS_KEY } from "@/lib/query/dshAccount";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import {
  useIsFetching,
  useQueryClient,
  type Query,
} from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useTranslation } from "react-i18next";
/** 授权中心各组账号行的额度缓存：`[服务, "quota", 账号]` */
const QUOTA_SERVICES = new Set(["claude_official", "codex_oauth", "agy_oauth"]);
function isAccountQuotaQuery({ queryKey }: Query): boolean {
  const [service, kind] = queryKey;
  if (service === DSH_ACCOUNT_STATUS_KEY[0]) return true;
  return (
    typeof service === "string" &&
    QUOTA_SERVICES.has(service) &&
    kind === "quota"
  );
}
/**
 * 授权中心页头的「全部刷新」：重查当前页面上所有账号行的额度（DeepSeek 是余额），
 * 跟每行自己的 ↻ 走同一份缓存，所以各行也会一起转圈。
 */
export function RefreshAllQuotaButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const fetching = useIsFetching({ predicate: isAccountQuotaQuery }) > 0;
  return (
    <Button
      type="button"
      variant="quiet"
      size="regular"
      disabled={fetching}
      onClick={() => {
        for (const query of queryClient
          .getQueryCache()
          .findAll({ queryKey: ["agy_oauth", "quota"], type: "active" })) {
          const id = query.queryKey[2];
          if (typeof id === "string") requestAgyQuotaRefresh(queryClient, id);
        }
        void queryClient.refetchQueries({
          type: "active",
          predicate: isAccountQuotaQuery,
        });
      }}
    >
      <RefreshCw
        className={cn("h-4 w-4", fetching && "motion-safe:animate-spin")}
        strokeWidth={2}
      />
      {t("authCenter.quota.refreshAll", { defaultValue: "全部刷新" })}
    </Button>
  );
}
