import { subscriptionApi } from "@/lib/api/subscription";
import { usageApi } from "@/lib/api/usage";
import type { AppId } from "@/lib/api/types";
import { subscriptionKeys } from "@/lib/query/subscription";
import { usageKeys } from "@/lib/query/usage";
import { useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { useTauriEvent } from "./useTauriEvent";
type UsageCacheUpdatedPayload =
  | {
      kind: "script";
      appType: AppId;
      providerId: string;
      revision?: string;
    }
  | {
      kind: "subscription";
      appType: AppId;
      revision?: string;
    };
/**
 * 后端 `UsageCache` 写入后会 emit `usage-cache-updated`，本 hook 把 payload 同步到
 * React Query 缓存，让托盘触发的刷新（不经前端）也能立刻反映到主界面，避免
 * React Query 与 Rust 侧两份缓存各自为战。
 */
export function useUsageCacheBridge() {
  const queryClient = useQueryClient();
  const updates = useRef(new WeakMap<object, bigint>());
  useEffect(
    () => () => {
      updates.current = new WeakMap();
    },
    [queryClient],
  );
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
      if (
        !payload.revision ||
        !/^[1-9]\d{0,19}$/.test(payload.revision) ||
        query.state.fetchStatus !== "idle"
      )
        return;
      const revisions = updates.current;
      const revision = BigInt(payload.revision);
      if (revision > 18446744073709551615n) return;
      const last = revisions.get(query);
      if (last !== undefined && revision <= last) return;
      revisions.set(query, revision);
      const state = query.state;
      const current =
        payload.kind === "subscription"
          ? await subscriptionApi.readSnapshot(
              payload.appType,
              payload.revision,
            )
          : await usageApi.readSnapshot(
              payload.providerId,
              payload.appType,
              payload.revision,
            );
      if (
        current &&
        updates.current === revisions &&
        revisions.get(query) === revision &&
        query.state === state &&
        queryClient.getQueryCache().find({ queryKey, exact: true }) === query
      ) {
        queryClient.setQueryData(queryKey, current);
      }
    },
  );
}
