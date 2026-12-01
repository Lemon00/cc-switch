import type { AppId } from "@/lib/api/types";
import { subscriptionKeys } from "@/lib/query/subscription";
import { usageKeys } from "@/lib/query/usage";
import type { UsageResult } from "@/types";
import type { SubscriptionQuota } from "@/types/subscription";
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { useTauriEvent } from "./useTauriEvent";
type UsageCacheUpdatedPayload =
  | {
      kind: "script";
      appType: AppId;
      providerId: string;
      data: UsageResult;
    }
  | {
      kind: "subscription";
      appType: AppId;
      data: SubscriptionQuota;
    };
/**
 * 后端 `UsageCache` 写入后会 emit `usage-cache-updated`，本 hook 把 payload 同步到
 * React Query 缓存，让托盘触发的刷新（不经前端）也能立刻反映到主界面，避免
 * React Query 与 Rust 侧两份缓存各自为战。
 */
export function useUsageCacheBridge() {
  const queryClient = useQueryClient();
  const updates = useRef(new WeakMap<object, object>());
  useEffect(() => () => {
    updates.current = new WeakMap();
  }, [queryClient]);
  useTauriEvent<UsageCacheUpdatedPayload>(
    "usage-cache-updated",
    async (payload) => {
      const queryKey =
        payload.kind === "script"
          ? usageKeys.script(payload.providerId, payload.appType)
          : subscriptionKeys.quota(payload.appType);
      const query = queryClient.getQueryCache().find({ queryKey, exact: true });
      // 后端仍可能完成已删除供应商的请求，也可能刷新从未展示的托盘配额。
      // 仅桥接已有缓存，避免事件重新创建已清理或未使用的查询。
      if (!query) return;
      const update = {};
      updates.current.set(query, update);
      await queryClient.cancelQueries({ queryKey, exact: true });
      if (
        updates.current.get(query) !== update ||
        queryClient.getQueryCache().find({ queryKey, exact: true }) !== query
      ) {
        return;
      }
      // 等待取消引起的状态回滚，再写入最新事件快照，阻止旧 invoke 迟到覆盖。
      queryClient.setQueryData<UsageResult | SubscriptionQuota>(
        queryKey,
        payload.data,
      );
    },
  );
}
