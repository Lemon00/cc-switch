import { invoke } from "@tauri-apps/api/core";
export type ManagedAuthProvider =
  | "codex_oauth"
  | "agy_oauth"
  | "claude_official";
export type CodexLoginMethod = "browser" | "device_code";
/**
 * 传给 `auth_start_login` 的登录方式（不传＝各服务的默认方式）。`copy_link` 只给 Claude 官方账号：
 * 授权中心关了「自动打开浏览器」时，让 Windows 上的 Claude Code 也别自己开浏览器。
 */
export type ManagedLoginMethod = CodexLoginMethod | "copy_link";
export type AuthCenterTarget = ManagedAuthProvider | "dsh_account";
export const CODEX_OAUTH_DUPLICATE_ACCOUNT_ERROR =
  "codex_oauth_duplicate_account";
export interface ManagedAuthAccount {
  id: string;
  provider: ManagedAuthProvider;
  login: string;
  avatar_url: string | null;
  authenticated_at: number;
  is_default: boolean;
  /** Codex-only: the account lacks identity or workspace metadata required for binding. */
  reauth_required?: boolean;

  requires_reauth: boolean;
  /** Claude official only: when the sign-in of an account not in Claude Code's default slot expires (ms, as last recorded). */
  login_expires_at?: number | null;
  /** Claude official only: plan (`pro` / `max` / `team` / `enterprise`) from the account's sign-in. */
  plan?: string | null;
  /** Claude official only: `rateLimitTier` (e.g. `default_claude_max_20x`), tells Max from Ultra (formerly Max 5x / 20x). */
  rate_limit_tier?: string | null;
}
export interface ManagedAuthStatus {
  provider: ManagedAuthProvider;
  authenticated: boolean;
  default_account_id: string | null;
  migration_error?: string | null;
  accounts: ManagedAuthAccount[];
  uncollected_login?: string | null;
  switch_incomplete?: boolean;
}
export interface ManagedAuthDeviceCodeResponse {
  provider: ManagedAuthProvider;
  device_code: string;
  user_code: string;
  verification_uri: string;
  expires_in: number;
  interval: number;
  /** 后端已经把登录页交给系统浏览器了（Claude 官方账号在 Windows 上由 Claude Code 自己打开），前端不要再开一次 */
  browser_opened?: boolean;
  login_surface?: "acp" | "terminal" | "desktop" | null;
}
export async function authStartLogin(
  authProvider: ManagedAuthProvider,
  targetAccountId?: string,
  loginMethod?: ManagedLoginMethod,
): Promise<ManagedAuthDeviceCodeResponse> {
  return invoke<ManagedAuthDeviceCodeResponse>("auth_start_login", {
    authProvider,
    targetAccountId: targetAccountId || null,
    ...(loginMethod ? { loginMethod } : {}),
  });
}
export async function authPollForAccount(
  authProvider: ManagedAuthProvider,
  deviceCode: string,
): Promise<ManagedAuthAccount | null> {
  return invoke<ManagedAuthAccount | null>("auth_poll_for_account", {
    authProvider,
    deviceCode,
  });
}
export async function authCancelLogin(
  authProvider: ManagedAuthProvider,
  deviceCode: string,
): Promise<boolean> {
  return invoke<boolean>("auth_cancel_login", {
    authProvider,
    deviceCode,
  });
}
export async function authListAccounts(
  authProvider: ManagedAuthProvider,
): Promise<ManagedAuthAccount[]> {
  return invoke<ManagedAuthAccount[]>("auth_list_accounts", {
    authProvider,
  });
}
export async function authGetStatus(
  authProvider: ManagedAuthProvider,
): Promise<ManagedAuthStatus> {
  return invoke<ManagedAuthStatus>("auth_get_status", {
    authProvider,
  });
}
export async function authRemoveAccount(
  authProvider: ManagedAuthProvider,
  accountId: string,
): Promise<void> {
  return invoke("auth_remove_account", {
    authProvider,
    accountId,
  });
}
export async function authSetDefaultAccount(
  authProvider: ManagedAuthProvider,
  accountId: string,
): Promise<void> {
  return invoke("auth_set_default_account", {
    authProvider,
    accountId,
  });
}
export async function authLogout(
  authProvider: ManagedAuthProvider,
): Promise<void> {
  return invoke("auth_logout", {
    authProvider,
  });
}
/** 有没有正在运行的 agy：在跑的 agy 还用切换前的账号，续期时可能把旧登录写回去。 */
export async function agyAccountIsRunning(): Promise<boolean> {
  return invoke<boolean>("agy_account_is_running");
}
/** Claude 官方账号登录：浏览器回不到本机时，把落地页地址或页面上的代码交给正在等待的登录。 */
export async function claudeAccountSubmitPaste(
  flowId: string,
  pasted: string,
): Promise<void> {
  return invoke("claude_account_submit_paste", { flowId, pasted });
}
/** 切卡时切换 Claude Code 登录的状态。 */
export interface ClaudeLoginSwitchStatus {
  /** 切到选了账号的官方卡时会切换登录（没被挡住） */
  active: boolean;
  /** 不切换登录的原因：配置目录在 WSL 里（账号功能不可用）；设了别的 Claude 配置目录覆盖 */
  blocked: "wsl" | "overrideDir" | null;
  /** Claude Code 现在登录的账号 key */
  live: string | null;
}
export async function getClaudeLoginSwitch(): Promise<ClaudeLoginSwitchStatus> {
  return invoke<ClaudeLoginSwitchStatus>("get_claude_login_switch");
}
/** 「添加账号」等待中再开一个跑 `agy` 的终端（不重置这次登录）。 */
export async function agyAccountOpenLoginTerminal(): Promise<void> {
  return invoke("agy_account_open_login_terminal");
}

/** 「添加账号」桌面端登录等待中打开 Antigravity 桌面端（不重置这次登录）。 */
export async function agyAccountOpenDesktop(): Promise<void> {
  return invoke("agy_account_open_desktop");
}

/** Antigravity ACP 登录：把用户粘贴的授权码或回调地址交给正在等待的 `agy acp --login`。 */
export async function agyAccountSubmitPaste(
  flowId: string,
  value: string,
): Promise<void> {
  return invoke("agy_account_submit_paste", { flowId, value });
}

/** 收录 Antigravity 当前登录的账号（已收录的就更新副本）。 */
export async function agyAccountImportCurrent(): Promise<ManagedAuthAccount> {
  return invoke<ManagedAuthAccount>("agy_account_import_current");
}

export const authApi = {
  agyAccountOpenLoginTerminal,
  agyAccountOpenDesktop,
  agyAccountSubmitPaste,
  agyAccountImportCurrent,
  authStartLogin,
  authPollForAccount,
  authCancelLogin,
  authListAccounts,
  authGetStatus,
  authRemoveAccount,
  authSetDefaultAccount,
  authLogout,
  agyAccountIsRunning,
  claudeAccountSubmitPaste,
  getClaudeLoginSwitch,
};
