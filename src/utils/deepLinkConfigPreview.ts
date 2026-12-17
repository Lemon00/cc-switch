import type { DeepLinkImportRequest } from "@/lib/api/deeplink";
import { decodeBase64Utf8 } from "@/lib/utils/base64";
import { isSensitiveConfigKey, maskSensitiveValue } from "@/utils/deeplinkRisk";
import { parse as parseToml, stringify as stringifyToml } from "smol-toml";
export interface ParsedDeepLinkConfig {
  type: "claude" | "codex" | "agy";
  env?: Record<string, string>;
  model?: string;
  models?: { id: string; effort: string }[];
  auth?: Record<string, string>;
  tomlConfig?: string;
}
const maskStructuredSecrets = (
  value: unknown,
  key = "",
  inheritedSensitive = false,
): unknown => {
  const sensitive = inheritedSensitive || isSensitiveConfigKey(key);
  if (typeof value === "string") {
    return sensitive ? maskSensitiveValue(value) : value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => maskStructuredSecrets(item, key, sensitive));
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>).map(
        ([childKey, childValue]) => [
          childKey,
          maskStructuredSecrets(childValue, childKey, sensitive),
        ],
      ),
    );
  }
  return value;
};
const sanitizeTomlForPreview = (configToml: string): string => {
  const parsed = parseToml(configToml) as Record<string, unknown>;
  return `${stringifyToml(maskStructuredSecrets(parsed) as Record<string, unknown>).trim()}\n`;
};
export function parseDeepLinkConfigPreview(
  request: Pick<
    DeepLinkImportRequest,
    "app" | "config" | "configFormat" | "model"
  >,
): ParsedDeepLinkConfig | null {
  if (!request.config) return null;
  try {
    const decoded = decodeBase64Utf8(request.config);
    const parsed = JSON.parse(decoded) as Record<string, unknown>;
    if (request.app === "claude") {
      return {
        type: "claude",
        env: (parsed.env as Record<string, string>) || {},
      };
    }
    if (request.app === "codex") {
      const config = typeof parsed.config === "string" ? parsed.config : "";
      return {
        type: "codex",
        auth: (parsed.auth as Record<string, string>) || {},
        tomlConfig: config ? sanitizeTomlForPreview(config) : "",
      };
    }
    if (request.app === "agy") {
      const env = parsed.env ?? parsed;
      if (!env || typeof env !== "object" || Array.isArray(env)) return null;
      const values = env as Record<string, unknown>;
      const config = parsed.config as
        | {
            model?: {
              name?: unknown;
            };
          }
        | undefined;
      const gateway = parsed.gateway as
        | {
            models?: unknown[];
            defaultModel?: string;
            modelOptions?: Record<
              string,
              { effortVariants?: string[]; defaultEffort?: string }
            >;
          }
        | undefined;
      const listed = Array.isArray(gateway?.models)
        ? gateway.models
            .filter((id): id is string => typeof id === "string")
            .map((id) => id.trim())
            .filter(Boolean)
        : [];
      const primary =
        request.model?.trim() || gateway?.defaultModel?.trim() || listed[0];
      const model = primary ?? config?.model?.name ?? values.GEMINI_MODEL;
      const models =
        primary && gateway
          ? [...new Set([primary, ...listed])].map((id) => {
              const options = gateway.modelOptions?.[id];
              const effort =
                options?.effortVariants
                  ?.map((level) =>
                    level === options.defaultEffort ? `${level}*` : level,
                  )
                  .join(" / ") ?? "";
              return { id, effort };
            })
          : undefined;
      return {
        type: "agy",
        models,
        env: Object.fromEntries(
          ["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL", "GEMINI_BASE_URL"]
            .filter((key) => typeof values[key] === "string")
            .map((key) => [key, values[key] as string]),
        ),
        model: typeof model === "string" ? model : undefined,
      };
    }
    return null;
  } catch (error) {
    console.error("Failed to parse deep link config preview:", error);
    return null;
  }
}
