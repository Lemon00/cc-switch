import { isOAuthProviderType } from "@/config/constants";
import type { AppId } from "@/lib/api";
import { getOpencodeProviderDeclaration } from "@/lib/providerConfig";
import { isPlainObject } from "@/lib/requestOverrides";
import { resolveManagedAccountId } from "@/lib/authBinding";
import type { Provider } from "@/types";
import {
  extractCodexBaseUrl,
  extractCodexExperimentalBearerToken,
  extractCodexWireApi,
  hasExplicitNonOpenAiCodexModelProvider,
  isCodexAnthropicWireApi,
  isCodexChatWireApi,
} from "@/utils/providerConfigUtils";
export const CODEX_OFFICIAL_PROVIDER_ID = "codex-official";
export type CodexOfficialIdentity =
  | "native_login"
  | "managed_account"
  | "api_key";
const nonEmptyString = (value: unknown): boolean =>
  typeof value === "string" && value.trim().length > 0;
function hasExplicitCodexThirdPartyUpstream(
  settings: Record<string, unknown>,
): boolean {
  const config = typeof settings.config === "string" ? settings.config : "";
  return (
    nonEmptyString(settings.baseUrl) ||
    nonEmptyString(settings.baseURL) ||
    nonEmptyString(settings.base_url) ||
    Boolean(extractCodexExperimentalBearerToken(config)) ||
    Boolean(extractCodexBaseUrl(config)) ||
    hasExplicitNonOpenAiCodexModelProvider(config)
  );
}
function hasStoredCodexApiKey(settings: Record<string, unknown>): boolean {
  const auth = settings.auth as Record<string, unknown> | undefined;
  return nonEmptyString(auth?.OPENAI_API_KEY);
}
export function resolveCodexOfficialIdentity(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): CodexOfficialIdentity | null {
  if (appId !== "codex") return null;
  const managedAccountId = resolveManagedAccountId(
    provider.meta,
    "codex_oauth",
  )?.trim();
  const hasFixedOfficialId = provider.id === CODEX_OFFICIAL_PROVIDER_ID;
  if (hasFixedOfficialId && provider.category === "official") {
    return managedAccountId ? "managed_account" : "native_login";
  }
  const settings = provider.settingsConfig as Record<string, unknown>;
  const auth = settings?.auth;
  const config = settings?.config;
  if (
    !auth ||
    typeof auth !== "object" ||
    Array.isArray(auth) ||
    (config != null && typeof config !== "string")
  ) {
    return null;
  }
  if (hasExplicitCodexThirdPartyUpstream(settings)) {
    return null;
  }
  if (managedAccountId) {
    return "managed_account";
  }
  if (hasStoredCodexApiKey(settings)) {
    return provider.category === "official" ? "api_key" : null;
  }
  return hasFixedOfficialId || provider.category === "official"
    ? "native_login"
    : null;
}
/**
 * 官方账号卡（对应后端 `codex_direct::is_official`）：Codex 早期绑定托管账号的官方卡
 * 没有 category，按身份认。
 */
export function isOfficialAccount(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  return (
    provider.category === "official" ||
    (appId === "agy" &&
      provider.meta?.partnerPromotionKey === "google-official") ||
    resolveCodexOfficialIdentity(appId, provider) !== null
  );
}
// Compare only aliases of the same published ID, as in mode::opencode::model_fingerprints.
function opencodeModelFingerprint(model: Record<string, unknown>, pkg: string) {
  const { disabled, modelID, package: override, ...fields } = model;
  return JSON.stringify([override ?? pkg, fields], (_, value) =>
    isPlainObject(value)
      ? Object.fromEntries(
          Object.keys(value)
            .sort()
            .map((key) => [key, value[key]]),
        )
      : value,
  );
}

// The backend validates the native schema on save. Check proxy eligibility
// separately so that direct-only declarations remain usable in direct mode.
function supportsOpencodeProxy(id: string, settings: unknown): boolean {
  const declaration = getOpencodeProviderDeclaration(settings, id);
  if (!declaration || !isPlainObject(declaration.settings)) return false;
  const { baseURL } = declaration.settings;
  if (typeof baseURL !== "string") return false;
  try {
    const url = new URL(baseURL.trim());
    if (!url.hostname || !["http:", "https:"].includes(url.protocol))
      return false;
  } catch {
    return false;
  }
  const chatPackage = (pkg: unknown) =>
    pkg === "aisdk:@ai-sdk/openai-compatible" ||
    pkg === "@opencode/ai/providers/openai-compatible";
  const { package: pkg, models } = declaration;
  if (typeof pkg !== "string" || !chatPackage(pkg)) return false;
  if (models === undefined) return true;
  if (!isPlainObject(models)) return false;
  const seen = new Map<string, Record<string, unknown>>();
  for (const [alias, model] of Object.entries(models)) {
    if (!alias.trim() || !isPlainObject(model)) return false;
    if (model.disabled === true) continue;
    const target = model.modelID === undefined ? alias : model.modelID;
    if (typeof target !== "string") return false;
    const modelId = target.trim();
    if (!modelId) continue;
    if (model.package !== undefined && !chatPackage(model.package))
      return false;
    const previous = seen.get(modelId);
    if (
      previous &&
      opencodeModelFingerprint(previous, pkg) !==
        opencodeModelFingerprint(model, pkg)
    )
      return false;
    seen.set(modelId, model);
  }
  return true;
}
/**
 * 能进故障转移队列（对应后端 `provider_router::provider_supports_failover`）：
 * Codex 官方账号卡靠客户端自己的登录走路由，不能和别家轮换。
 */
export function supportsFailover(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  if (appId === "opencode") {
    return (
      provider.category !== "official" &&
      supportsOpencodeProxy(provider.id, provider.settingsConfig)
    );
  }
  if (appId === "agy") {
    const settings = provider.settingsConfig as {
      env?: { GEMINI_API_KEY?: string; GOOGLE_GEMINI_BASE_URL?: string };
      gateway?: { caCertPath?: string; wireProtocol?: string };
    };
    const configured = settings?.gateway?.wireProtocol;
    const key = settings?.env?.GEMINI_API_KEY;
    const endpoint = settings?.env?.GOOGLE_GEMINI_BASE_URL;
    const ca = settings?.gateway?.caCertPath;
    if (configured != null && typeof configured !== "string") return false;
    const protocol = configured?.trim() || "genai";
    return (
      !isOfficialAccount(appId, provider) &&
      typeof key === "string" &&
      key.trim() !== "" &&
      (ca == null || (typeof ca === "string" && !ca.trim())) &&
      (protocol === "genai" ||
        (protocol === "openai" &&
          typeof endpoint === "string" &&
          endpoint.trim() !== ""))
    );
  }
  return !supportsOfficialProxyTakeover(appId, provider);
}
/**
 * 能否做「检测连通」（对 base_url 的可达性探测）。
 *
 * 探测需要一个真实的上游地址，所以两类卡片不参与：
 * - 官方账号卡：base_url 故意留空，走客户端默认 / OAuth 端点；
 * - OMO / OMO Slim：`settings_config` 里只有 agents / categories 的模型映射，
 *   没有供应商连接设置，后端无从解析探测目标。要测上游请到它引用的
 *   OpenCode 供应商卡片上测。
 */
export function supportsConnectivityCheck(
  appId: AppId,
  provider: Pick<Provider, "category">,
): boolean {
  if (appId === "dsh") return false;
  return (
    provider.category !== "official" &&
    provider.category !== "omo" &&
    provider.category !== "omo-slim"
  );
}
/** Keep the UI capability rule aligned with the Rust takeover policy. */
export function supportsOfficialProxyTakeover(
  appId: AppId,
  provider: Pick<Provider, "id" | "category" | "meta" | "settingsConfig">,
): boolean {
  const identity = resolveCodexOfficialIdentity(appId, provider);
  if (!identity || identity === "api_key") return false;
  if (
    provider.id === CODEX_OFFICIAL_PROVIDER_ID ||
    identity === "managed_account"
  ) {
    return true;
  }
  return true;
}
export function providerNeedsRouting(
  appId: AppId,
  provider: Provider,
): boolean {
  if (isOfficialAccount(appId, provider)) return false;
  const isManagedOAuth = isOAuthProviderType(provider.meta?.providerType);
  if (appId !== "claude" && appId !== "codex") {
    return false;
  }
  // 托管 OAuth：凭据由代理注入，与 apiFormat 无关，必须接管。
  if (isManagedOAuth) return true;
  if (appId === "claude") {
    const fmt = provider.meta?.apiFormat;
    // Claude 原生是 Anthropic 格式，任何非 anthropic 格式都需要代理转换。
    return provider.meta?.isFullUrl === true || (!!fmt && fmt !== "anthropic");
  }
  if (appId === "codex") {
    const fmt = provider.meta?.apiFormat;
    // Codex 原生是 Responses，仅 Chat / Anthropic 需要转换（Responses 直连）。
    if (
      provider.meta?.isFullUrl === true ||
      fmt === "openai_chat" ||
      fmt === "anthropic" ||
      fmt === "gemini_native"
    )
      return true;
    const config = (provider.settingsConfig as Record<string, unknown>)?.config;
    return (
      typeof config === "string" &&
      (isCodexChatWireApi(extractCodexWireApi(config)) ||
        isCodexAnthropicWireApi(extractCodexWireApi(config)))
    );
  }
  return false;
}
