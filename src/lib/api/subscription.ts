import type {
  ClaudeAccountPlan,
  ClaudeAccountQuota,
  SubscriptionQuota,
} from "@/types/subscription";
import { invoke } from "@tauri-apps/api/core";
export const subscriptionApi = {
  getAgyLastQuota: (accountId?: string): Promise<SubscriptionQuota | null> =>
    invoke("agy_account_last_quota", { accountId: accountId ?? null }),
  readSnapshot: (
    tool: string,
    revision: string,
  ): Promise<SubscriptionQuota | null> =>
    invoke("read_subscription_snapshot", { tool, revision }),
  getQuota: (tool: string, force = false): Promise<SubscriptionQuota> =>
    invoke("get_subscription_quota", { tool, force }),
  getCodexOauthQuota: (accountId: string | null): Promise<SubscriptionQuota> =>
    invoke("get_codex_oauth_quota", { accountId }),

  /** 绑了账号的 Claude 官方卡：按那个账号自己的登录查，带上它的套餐 */
  getClaudeAccountQuota: (accountId: string): Promise<ClaudeAccountQuota> =>
    invoke("get_claude_account_quota", { accountId }),
  /** Claude Code 默认登录的套餐（没绑账号的官方卡显示） */
  getClaudeDefaultPlan: (): Promise<ClaudeAccountPlan | null> =>
    invoke("get_claude_default_plan"),
  getAgyAccountQuota: (
    accountId: string,
    force = false,
  ): Promise<SubscriptionQuota> =>
    invoke("agy_account_quota", { accountId, force }),
  getCodingPlanQuota: (
    baseUrl: string,
    apiKey: string,
    // 火山方舟用账号 AK/SK 签名查询用量；其他供应商不传。
    accessKeyId?: string,
    secretAccessKey?: string,
    // 智谱团队版（zhipu_team）靠显式标识路由（base_url 与个人版相同无法区分）。
    codingPlanProvider?: string,
    teamOrganizationId?: string,
    teamProjectId?: string,
  ): Promise<SubscriptionQuota> =>
    invoke("get_coding_plan_quota", {
      baseUrl,
      apiKey,
      accessKeyId,
      secretAccessKey,
      codingPlanProvider,
      teamOrganizationId,
      teamProjectId,
    }),
  getBalance: (
    baseUrl: string,
    apiKey: string,
  ): Promise<import("@/types").UsageResult> =>
    invoke("get_balance", { baseUrl, apiKey }),
};
