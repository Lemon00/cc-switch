import { mcpApi } from "@/lib/api/mcp";
import type { McpAppId } from "@/config/appCapabilities";
import { invalidateQueriesAfterChange } from "@/lib/query/invalidation";
import { runSequentialBulkAction } from "@/lib/utils/sequentialBulkAction";
import type { McpServer, McpServersMap } from "@/types";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
export const MCP_SERVERS_QUERY_KEY = ["mcp", "all"] as const;
/**
 * 查询所有 MCP 服务器（统一管理）
 */
export function useAllMcpServers() {
  return useQuery({
    queryKey: MCP_SERVERS_QUERY_KEY,
    queryFn: () => mcpApi.getAllServers(),
  });
}
/**
 * 添加或更新 MCP 服务器
 */
/** 编辑页保存用的 mutation key：页面据此在保存进行中锁住导航 */
export const MCP_UPSERT_MUTATION_KEY = ["mcp", "upsert"] as const;
export function useUpsertMcpServer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationKey: MCP_UPSERT_MUTATION_KEY,
    mutationFn: (server: McpServer) => mcpApi.upsertUnifiedServer(server),
    // Refresh the authoritative snapshot after either a commit or rollback.
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
/** Toggle multiple MCP servers serially to avoid lost whole-file writes. */
export function useBulkToggleMcpApp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      serverIds,
      app,
      enabled,
    }: {
      serverIds: string[];
      app: McpAppId;
      enabled: boolean;
    }) =>
      runSequentialBulkAction(serverIds, (serverId) =>
        mcpApi.toggleApp(serverId, app, enabled),
      ),
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
/**
 * 切换 MCP 服务器在特定应用的启用状态
 */
export function useToggleMcpApp() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      serverId,
      app,
      enabled,
    }: {
      serverId: string;
      app: McpAppId;
      enabled: boolean;
    }) => mcpApi.toggleApp(serverId, app, enabled),
    // 乐观更新：点了格子立刻翻过来，不等写完再刷新；失败时回滚
    onMutate: async ({ serverId, app, enabled }) => {
      await queryClient.cancelQueries({ queryKey: MCP_SERVERS_QUERY_KEY });
      const previous = queryClient.getQueryData<McpServersMap>(
        MCP_SERVERS_QUERY_KEY,
      );
      const server = previous?.[serverId];
      if (previous && server) {
        queryClient.setQueryData<McpServersMap>(MCP_SERVERS_QUERY_KEY, {
          ...previous,
          [serverId]: { ...server, apps: { ...server.apps, [app]: enabled } },
        });
      }
      return { previousEnabled: server?.apps[app] };
    },
    onError: (_error, { serverId, app, enabled }, context) => {
      if (context?.previousEnabled !== undefined) {
        queryClient.setQueryData<McpServersMap>(
          MCP_SERVERS_QUERY_KEY,
          (current) => {
            const server = current?.[serverId];
            if (!current || !server || server.apps[app] !== enabled)
              return current;
            return {
              ...current,
              [serverId]: {
                ...server,
                apps: { ...server.apps, [app]: context.previousEnabled },
              },
            };
          },
        );
      }
    },
    // Always reconcile optimistic state with the committed database snapshot.
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
/**
 * 删除 MCP 服务器
 */
export function useDeleteMcpServer() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => mcpApi.deleteUnifiedServer(id),
    // Reconcile with the database after deletion or compensating rollback.
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
/**
 * 按这里的开关把 MCP 重新写进各应用的配置（不传 apps＝全部受管应用），逐应用返回结果
 */
export function useResyncMcpToApps() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (apps?: McpAppId[]) => mcpApi.resyncToApps(apps),
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
/**
 * 从所有应用导入 MCP 服务器
 */
export function useImportMcpFromApps() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => mcpApi.importFromApps(),
    // 后端是 best-effort 导入：部分应用失败会返回错误，但其余应用的
    // 服务器已经入库，失败时也要刷新列表。
    onSettled: () =>
      invalidateQueriesAfterChange(queryClient, {
        queryKey: MCP_SERVERS_QUERY_KEY,
      }),
  });
}
