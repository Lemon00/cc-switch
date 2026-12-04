import { PROVIDER_TYPES } from "@/config/constants";
import type { ManagedAuthStatus } from "@/lib/api/auth";
import { subscriptionApi } from "@/lib/api/subscription";
import type { AppId } from "@/lib/api/types";
import { resolveManagedAccountId } from "@/lib/authBinding";
import type { ProviderMeta } from "@/types";
import type {
  ClaudeAccountPlan,
  SubscriptionQuota,
} from "@/types/subscription";
import { extractErrorMessage } from "@/utils/errorUtils";
import {
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
  type UseQueryResult,
} from "@tanstack/react-query";
import { useEffect, useRef } from "react";
import { refreshManagedAuthCaches } from "./authCache";
import { useLastGoodRef } from "./lastGoodReset";
import { resolveDisplayUsage, type LastGoodSnapshot } from "./queries";
import { subscriptionKeys } from "./subscriptionKeys";
import { usagePollingInterval } from "./polling";
export { subscriptionKeys } from "./subscriptionKeys";
const REFETCH_INTERVAL = 5 * 60 * 1000; // 5 minutes
/**
 * reject 且无可展示值时的失败占位：首次查询就失败（data 为 undefined），或
 * react-query 保留的旧成功已超出 keep-last-good 窗口——合成一个失败结果，让
 * 订阅视图仍渲染「查询失败」+ 刷新按钮，而不是 footer 整体消失、无从手动重查。
 */
const QUERY_REJECTED_PLACEHOLDER: SubscriptionQuota = {
  tool: "",
  credentialStatus: "valid",
  credentialMessage: null,
  success: false,
  tiers: [],
  extraUsage: null,
  error: null,
  queriedAt: null,
};
/**
 * Keep-last-good：与 useUsageQuery 同一策略（resolveDisplayUsage）。
 *
 * 后端对纯传输失败（网络/超时/读体中断）已 reject——react-query 保留上次 data
 * 并触发 retry，但那份 data 是陈旧的：以 `rejected` 标志交给 resolveDisplayUsage
 * 按同一窗口处理（窗口内继续展示，超窗透出失败），与仍以 `Ok(success:false)`
 * 返回的瞬时失败（HTTP 5xx/429）行为一致。确定性失败（过期/鉴权/解析）不掩盖，
 * 立即透出。
 *
 * 用查询实例隔离身份；显式 reset 时同步丢弃快照，避免用上一个账号的额度
 * 掩盖新账号的瞬时失败，即使 React 合并了 reset 和失败响应的通知。
 */
function useQuotaKeepLastGood(
  query: UseQueryResult<SubscriptionQuota>,
  queryKey: QueryKey,
) {
  const lastGoodRef = useLastGoodRef<LastGoodSnapshot<SubscriptionQuota>>(
    queryKey,
    query.data === undefined,
  );
  const { data, lastGood } = resolveDisplayUsage(
    query.data,
    query.dataUpdatedAt,
    lastGoodRef.current.snap,
    Date.now(),
    { rejected: query.isError },
  );
  lastGoodRef.current.snap = lastGood;
  return {
    ...query,
    data:
      data ??
      (query.isError
        ? {
            ...QUERY_REJECTED_PLACEHOLDER,
            error: extractErrorMessage(query.error) || null,
          }
        : undefined),
  };
}
/**
 * 开了自动查询时按 `minutes` 分钟轮询（至少 1 分钟），后台和窗口聚焦时也重取；没开或间隔为 0 时都不重取。
 */
function autoRefetch(
  autoQuery: boolean,
  minutes: number,
): {
  refetchInterval: number | false;
  refetchIntervalInBackground: boolean;
  refetchOnWindowFocus: boolean;
} {
  const refetchInterval = autoQuery ? usagePollingInterval(minutes) : false;
  return {
    refetchInterval,
    refetchIntervalInBackground: Boolean(refetchInterval),
    refetchOnWindowFocus: Boolean(refetchInterval),
  };
}
export function useSubscriptionQuota(
  appId: AppId,
  enabled: boolean,
  autoQuery = false,
  autoQueryIntervalMinutes = 5,
) {
  const manual = useRef(false);
  const query = useQuery({
    queryKey: subscriptionKeys.quota(appId),
    queryFn: () => {
      const force = manual.current;
      manual.current = false;
      return appId === "agy" && !force && !autoQuery
        ? subscriptionApi
            .getAgyLastQuota()
            .then((value) => value ?? noAgySnapshot)
        : subscriptionApi.getQuota(appId, force);
    },
    enabled: enabled && ["claude", "codex", "agy"].includes(appId),
    ...autoRefetch(autoQuery, autoQueryIntervalMinutes),
    staleTime:
      usagePollingInterval(autoQueryIntervalMinutes) || REFETCH_INTERVAL,
    retry: appId === "agy" ? false : 1,
  });
  const displayed = useQuotaKeepLastGood(query, subscriptionKeys.quota(appId));
  return {
    ...displayed,
    refetch: (...args: Parameters<typeof query.refetch>) => {
      manual.current = true;
      return query.refetch(...args);
    },
  };
}
export interface UseCodexOauthQuotaOptions {
  enabled?: boolean;
  /** 是否启用自动轮询与窗口 focus 重取 */
  autoQuery?: boolean;
  autoQueryIntervalMinutes?: number;
}
/**
 * Codex OAuth 订阅额度查询 hook（按账号 ID）
 *
 * 直接以 cc-switch 自管的 ChatGPT 账号 ID 查询额度，供认证中心里逐个账号
 * 展示用量时复用。Query key 与 `useCodexOauthQuota` 一致，绑定到同一账号的
 * 供应商卡片与账号列表会自动去重共享同一份请求缓存。
 * accountId 为 null 时使用 "default" 占位，让后端 fallback 到默认账号。
 */
export function useCodexOauthQuotaByAccountId(
  accountId: string | null,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 5,
  } = options;
  const query = useQuery({
    queryKey: ["codex_oauth", "quota", accountId ?? "default"],
    queryFn: () => subscriptionApi.getCodexOauthQuota(accountId),
    enabled,
    ...autoRefetch(autoQuery, autoQueryIntervalMinutes),
    staleTime:
      usagePollingInterval(autoQueryIntervalMinutes) || REFETCH_INTERVAL,
    retry: 1,
  });
  return useQuotaKeepLastGood(query, [
    "codex_oauth",
    "quota",
    accountId ?? "default",
  ]);
}
/**
 * Codex OAuth (ChatGPT Plus/Pro 反代) 订阅额度查询 hook
 *
 * 与 `useSubscriptionQuota` 平行：数据走 cc-switch 自管的 OAuth token，
 * 而不是 Codex CLI 的 ~/.codex/auth.json。账号 ID 从供应商 meta 的
 * authBinding 中解析，再委托给 `useCodexOauthQuotaByAccountId`。
 */
export function useCodexOauthQuota(
  meta: ProviderMeta | undefined,
  options: UseCodexOauthQuotaOptions = {},
) {
  const accountId = resolveManagedAccountId(meta, PROVIDER_TYPES.CODEX_OAUTH);
  return useCodexOauthQuotaByAccountId(accountId, options);
}

/**
 * Antigravity 账号的额度快照。手动刷新当前登录的号，其他账号只读历史快照。
 * 授权中心逐个账号、以及绑了这个账号的官方卡共用同一份缓存。
 */
export function useAgyAccountQuota(
  accountId: string,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 5,
  } = options;
  const manual = useRef(false);
  const client = useQueryClient();
  const query = useQuery({
    queryKey: ["agy_oauth", "quota", accountId],
    queryFn: () => {
      const force = manual.current || consumeAgyQuotaRefresh(client, accountId);
      manual.current = false;
      return force || autoQuery
        ? subscriptionApi.getAgyAccountQuota(accountId, force)
        : subscriptionApi
            .getAgyLastQuota(accountId)
            .then((value) => value ?? noAgySnapshot);
    },
    enabled,
    ...autoRefetch(autoQuery, autoQueryIntervalMinutes),
    staleTime: REFETCH_INTERVAL,
    retry: false,
  });
  const displayed = useQuotaKeepLastGood(query, [
    "agy_oauth",
    "quota",
    accountId,
  ]);
  return {
    ...displayed,
    refetch: (...args: Parameters<typeof query.refetch>) => {
      manual.current = true;
      return query.refetch(...args);
    },
  };
}
/**
 * 绑了账号的 Claude 官方卡额度（按账号查）：在用的号读默认登录，没在用的读它自己的账号目录。
 * 令牌过期时后端会在那个目录里跑一次 `claude -p /usage`（Claude Code 自己刷新），可能要几秒。
 */
export function useClaudeAccountQuota(
  accountId: string,
  options: UseCodexOauthQuotaOptions = {},
) {
  const {
    enabled = true,
    autoQuery = false,
    autoQueryIntervalMinutes = 5,
  } = options;
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["claude_official", "quota", accountId],
    queryFn: () => subscriptionApi.getClaudeAccountQuota(accountId),
    enabled,
    ...autoRefetch(autoQuery, autoQueryIntervalMinutes),
    staleTime: REFETCH_INTERVAL,
    retry: 1,
  });
  // 套餐变化时的账号列表失效放到 settled 之后，避免 queryFn 内写缓存副作用
  useEffect(() => {
    if (!query.isSuccess || !query.data) return;
    refreshAccountsOnPlanChange(queryClient, accountId, query.data.plan);
  }, [
    accountId,
    queryClient,
    query.data,
    query.dataUpdatedAt,
    query.isSuccess,
  ]);
  return useQuotaKeepLastGood(query, ["claude_official", "quota", accountId]);
}
/**
 * 查额度时后端顺手把凭据里的套餐记进了账号；和账号列表里的不一样（升级 / 降级过）时重新拉
 * 列表，卡片副标题和授权中心显示的套餐就跟着变。
 */
function refreshAccountsOnPlanChange(
  queryClient: QueryClient,
  accountId: string,
  plan: ClaudeAccountPlan | null | undefined,
) {
  if (!plan?.subscriptionType) return;
  const statusKey = ["managed-auth-status", "claude_official"];
  const account = queryClient
    .getQueryData<ManagedAuthStatus>(statusKey)
    ?.accounts.find((item) => item.id === accountId);
  if (!account) return;
  if (
    (account.plan ?? null) !== plan.subscriptionType ||
    (account.rate_limit_tier ?? null) !== (plan.rateLimitTier ?? null)
  ) {
    void queryClient.invalidateQueries({ queryKey: statusKey });
  }
}
/**
 * Claude Code 默认登录的套餐（没绑账号的官方卡显示）。默认登录会随切卡、在 Claude Code 里
 * 重新登录而变，所以不久存，回到窗口时重读。
 */
export function useClaudeDefaultPlan(enabled: boolean) {
  return useQuery({
    queryKey: ["claude_official", "default_plan"],
    queryFn: () => subscriptionApi.getClaudeDefaultPlan(),
    enabled,
    staleTime: 60 * 1000,
    refetchOnWindowFocus: true,
    retry: false,
  });
}

export const agyAuthStatusQuery = {
  staleTime: 30_000,
  refetchOnWindowFocus: false,
} as const;
export const invalidateAgyLoginCaches = (client: QueryClient) =>
  refreshManagedAuthCaches(client, "agy_oauth");
const noAgySnapshot: SubscriptionQuota = {
  tool: "agy",
  credentialStatus: "not_found",
  credentialMessage: null,
  success: false,
  tiers: [],
  extraUsage: null,
  error: null,
  queriedAt: null,
};

const manualAgyRefreshes = new WeakMap<QueryClient, Set<string>>();
export function requestAgyQuotaRefresh(client: QueryClient, accountId: string) {
  let ids = manualAgyRefreshes.get(client);
  if (!ids) {
    ids = new Set();
    manualAgyRefreshes.set(client, ids);
  }
  ids.add(accountId);
}
function consumeAgyQuotaRefresh(client: QueryClient, accountId: string) {
  return manualAgyRefreshes.get(client)?.delete(accountId) ?? false;
}
