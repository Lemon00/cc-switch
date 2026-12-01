import { invalidateQueriesAfterChange } from "@/lib/query/invalidation";
import { usageLogQueryFilters } from "@/lib/query/usageKeys";
import { focusManager, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { useTauriEvent } from "./useTauriEvent";
/**
 * 首个用量事件立即刷新；刷新期间的事件合并成下一轮，避免重复取消慢查询。
 * 日志变化不重取模型价格或远端余额。
 *
 * 后端在 `proxy_request_logs` 写入新行时会 emit 该事件（200ms 防抖合并），
 *
 * 该 hook 只挂在 UsageDashboard 上，避免在主界面其他位置无意义触发。
 */
export function useUsageEventBridge() {
  const queryClient = useQueryClient();
  const refreshState = useRef({ active: true, running: false, pending: false });
  useEffect(() => {
    const state = { active: true, running: false, pending: false };
    refreshState.current = state;
    return () => {
      state.active = false;
    };
  }, [queryClient]);
  useTauriEvent("usage-log-recorded", async () => {
    const state = refreshState.current;
    state.pending = true;
    if (state.running || !state.active) return;
    state.running = true;
    try {
      while (state.active && state.pending) {
        state.pending = false;
        // Cancel pre-event reads once per batch, including an initial read with
        // no cached data. Further events wait for this batch to finish.
        await invalidateQueriesAfterChange(queryClient, {
          ...usageLogQueryFilters,
          refetchType: focusManager.isFocused() ? "active" : "none",
        });
      }
    } finally {
      state.running = false;
    }
  });
}
