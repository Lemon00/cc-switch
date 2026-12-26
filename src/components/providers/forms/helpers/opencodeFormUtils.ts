import { REASONING_LEVELS } from "@/config/reasoningLevels";
import { getOpencodeProviderDeclaration } from "@/lib/providerConfig";
import { isPlainObject } from "@/lib/requestOverrides";
import type { OpenCodeModel, OpenCodeProviderConfig } from "@/types";
// ── Default configs ──────────────────────────────────────────────────
export const CLAUDE_DEFAULT_CONFIG = JSON.stringify({ env: {} }, null, 2);
export const CODEX_DEFAULT_CONFIG = JSON.stringify(
  { auth: {}, config: "" },
  null,
  2,
);
export const AGY_DEFAULT_CONFIG = JSON.stringify(
  {
    env: {
      GOOGLE_GEMINI_BASE_URL: "",
      GEMINI_API_KEY: "",
      GEMINI_MODEL: "gemini-3.6-flash",
    },
  },
  null,
  2,
);
export const OPENCODE_DEFAULT_PACKAGE = "aisdk:@ai-sdk/openai-compatible";
export function normalizeOpencodePackage(packageName: string): string {
  return packageName.startsWith("@ai-sdk/")
    ? `aisdk:${packageName}`
    : packageName;
}
export const OPENCODE_DEFAULT_CONFIG = JSON.stringify(
  {
    package: OPENCODE_DEFAULT_PACKAGE,
    settings: {
      baseURL: "",
      apiKey: "",
      setCacheKey: true,
    },
    models: {},
  },
  null,
  2,
);
export const OPENCODE_KNOWN_OPTION_KEYS = [
  "baseURL",
  "apiKey",
  "headers",
] as const;
// Contains ":", which is not valid in an HTTP field name, so it cannot
// collide with a legitimate custom header from an existing configuration.
export { REQUEST_HEADER_DRAFT_PREFIX as OPENCODE_HEADER_DRAFT_PREFIX } from "./requestHeaders";
export const OPENCODE_EXTRA_OPTION_DRAFT_PREFIX = "draft-option:";
// ── Pure functions ───────────────────────────────────────────────────
export {
  getOpencodeDeclaredModels,
  hasNativeOpencodeDefinition,
  isNativeOpencodeConfig,
  hasOpencodeDefinition,
  getOpencodeProviderDeclaration,
} from "@/lib/providerConfig";
export { buildOmoProfilePreview } from "@/types/omo";
export function isKnownOpencodeOptionKey(key: string): boolean {
  return OPENCODE_KNOWN_OPTION_KEYS.includes(
    key as (typeof OPENCODE_KNOWN_OPTION_KEYS)[number],
  );
}
export function parseOpencodeConfig(
  settingsConfig?: Record<string, unknown>,
  providerId?: string,
): OpenCodeProviderConfig {
  const normalize = (
    parsed: Partial<OpenCodeProviderConfig>,
  ): OpenCodeProviderConfig => ({
    package:
      typeof parsed.package === "string"
        ? normalizeOpencodePackage(parsed.package)
        : settingsConfig
          ? ""
          : OPENCODE_DEFAULT_PACKAGE,
    settings:
      parsed.settings && typeof parsed.settings === "object"
        ? (parsed.settings as OpenCodeProviderConfig["settings"])
        : {},
    ...(isPlainObject(parsed.headers) ? { headers: parsed.headers } : {}),
    models:
      parsed.models && typeof parsed.models === "object"
        ? (parsed.models as Record<string, OpenCodeModel>)
        : {},
  });
  try {
    const parsed =
      getOpencodeProviderDeclaration(
        settingsConfig ?? JSON.parse(OPENCODE_DEFAULT_CONFIG),
        providerId,
      ) ?? {};
    return normalize(parsed);
  } catch {
    return {
      package: OPENCODE_DEFAULT_PACKAGE,
      settings: {},
      models: {},
    };
  }
}
export function parseOpencodeConfigStrict(
  settingsConfig?: Record<string, unknown>,
  providerId?: string,
): OpenCodeProviderConfig {
  const parsed = getOpencodeProviderDeclaration(
    settingsConfig ?? JSON.parse(OPENCODE_DEFAULT_CONFIG),
    providerId,
  );
  if (!parsed) throw new Error("OpenCode requires a V2 provider declaration");
  return {
    package:
      typeof parsed.package === "string"
        ? normalizeOpencodePackage(parsed.package)
        : settingsConfig
          ? ""
          : OPENCODE_DEFAULT_PACKAGE,
    settings:
      parsed.settings && typeof parsed.settings === "object"
        ? (parsed.settings as OpenCodeProviderConfig["settings"])
        : {},
    models:
      parsed.models && typeof parsed.models === "object"
        ? (parsed.models as Record<string, OpenCodeModel>)
        : {},
  };
}
export const OPENCODE_KNOWN_MODEL_KEYS = [
  "name",
  "limit",
  "options",
  "capabilities",
] as const;
export function isKnownModelKey(key: string): boolean {
  return OPENCODE_KNOWN_MODEL_KEYS.includes(
    key as (typeof OPENCODE_KNOWN_MODEL_KEYS)[number],
  );
}
export type OpenCodeModelDialect = "opencode" | "dsh";
type Modalities = {
  input: string[];
  output?: string[];
};
function isStringList(value: unknown): value is string[] {
  return (
    Array.isArray(value) && value.every((item) => typeof item === "string")
  );
}
function isModalities(value: unknown): value is Modalities {
  return (
    isPlainObject(value) &&
    isStringList(value.input) &&
    (value.output === undefined || isStringList(value.output))
  );
}
const REASONING_EFFORT_LEVEL_SET = new Set<string>(REASONING_LEVELS);
export function isReasoningEffortMap(
  value: unknown,
): value is Record<string, string | null> {
  if (!isPlainObject(value)) return false;
  const entries = Object.entries(value);
  return (
    entries.length > 0 &&
    entries.every(
      ([key, item]) =>
        REASONING_EFFORT_LEVEL_SET.has(key) &&
        (item === null || typeof item === "string"),
    )
  );
}
/** 展开区有专门控件的字段不在「模型属性」里重复；形状认不出的照旧留在那里，免得藏起来改不了。 */
function hasDedicatedControl(
  key: string,
  value: unknown,
  dialect: OpenCodeModelDialect,
): boolean {
  switch (key) {
    case "reasoning":
      return typeof value === "boolean";
    case "modalities":
      return isModalities(value);
    case "reasoningEfforts":
      return (
        dialect === "dsh" && (value === false || isReasoningEffortMap(value))
      );
    case "compat":
      return dialect === "dsh" && isPlainObject(value);
    default:
      return false;
  }
}
export function modelSupportsReasoning(
  model: OpenCodeModel,
  dialect: OpenCodeModelDialect,
): boolean {
  if (dialect === "opencode") {
    const capabilities = isPlainObject(model.capabilities)
      ? model.capabilities
      : undefined;
    const reasoning = capabilities?.reasoning;
    if (reasoning === false) return false;
    if (isPlainObject(reasoning) && typeof reasoning.supported === "boolean") {
      return reasoning.supported;
    }
    return false;
  }
  if (typeof model.reasoning === "boolean") return model.reasoning;
  return dialect === "dsh" && isReasoningEffortMap(model.reasoningEfforts);
}
// 与后端给「开了思考、没写档位」的模型补的默认档位一致（dsh_config.rs）
const DSH_DEFAULT_REASONING_EFFORTS = {
  off: null,
  low: "low",
  medium: "medium",
  high: "high",
};
export function withModelReasoning(
  model: OpenCodeModel,
  enabled: boolean,
  dialect: OpenCodeModelDialect,
): OpenCodeModel {
  const next = { ...model };
  if (dialect === "dsh") {
    // DSH 只看 reasoningEfforts：false 表示不思考，对象是提供的档位
    next.reasoning = enabled;
    next.reasoningEfforts = enabled
      ? isReasoningEffortMap(model.reasoningEfforts)
        ? model.reasoningEfforts
        : { ...DSH_DEFAULT_REASONING_EFFORTS }
      : false;
  } else {
    const { reasoning: _legacyReasoning, ...rest } = next;
    const capabilities = isPlainObject(next.capabilities)
      ? { ...next.capabilities }
      : {};
    const current = isPlainObject(capabilities.reasoning)
      ? capabilities.reasoning
      : {};
    capabilities.reasoning = { ...current, supported: enabled };
    return { ...rest, capabilities };
  }
  return next;
}
export function modelSupportsImageInput(model: OpenCodeModel): boolean {
  const capabilities = isPlainObject(model.capabilities)
    ? model.capabilities
    : undefined;
  const input = isStringList(capabilities?.input) ? capabilities.input : [];
  return input.includes("image");
}
export function withModelImageInput(
  model: OpenCodeModel,
  enabled: boolean,
): OpenCodeModel {
  const { modalities: _legacyModalities, ...rest } = model;
  const existingCapabilities = isPlainObject(model.capabilities)
    ? model.capabilities
    : {};
  const legacy = isModalities(model.modalities) ? model.modalities : null;
  const currentInput = isStringList(existingCapabilities.input)
    ? existingCapabilities.input
    : (legacy?.input ?? ["text"]);
  const input = currentInput.filter((item) => item !== "image");
  const capabilities = {
    ...existingCapabilities,
    input: enabled ? [...input, "image"] : input,
    ...(existingCapabilities.output === undefined && legacy?.output
      ? { output: legacy.output }
      : {}),
    ...(existingCapabilities.tools === undefined && legacy
      ? { tools: true }
      : {}),
  };
  return {
    ...rest,
    capabilities,
  };
}
export function getModelExtraFields(
  model: OpenCodeModel,
  dialect: OpenCodeModelDialect = "opencode",
): Record<string, string> {
  const extra: Record<string, string> = {};
  for (const [k, v] of Object.entries(model)) {
    if (!isKnownModelKey(k) && !hasDedicatedControl(k, v, dialect)) {
      extra[k] = typeof v === "string" ? v : JSON.stringify(v);
    }
  }
  return extra;
}
export function formatOpencodeExtraOptionValue(value: unknown): string {
  return typeof value === "string" ? value : JSON.stringify(value);
}
export function toOpencodeExtraOptions(
  options: OpenCodeProviderConfig["settings"],
): Record<string, string> {
  const extra: Record<string, string> = {};
  for (const [k, v] of Object.entries(options || {})) {
    if (!isKnownOpencodeOptionKey(k)) {
      extra[k] = formatOpencodeExtraOptionValue(v);
    }
  }
  return extra;
}
/**
 * Reconciles the extra-option row editor's string map into the stored
 * `options` object in place. Rows whose text still matches the stored
 * value's display form were not touched by the user, so their stored
 * values (types included) are kept as-is; a renamed row carries its old
 * display text under the new key, so its stored value is re-homed from
 * the key that vanished from the rows. Only added, edited and removed
 * rows are rewritten.
 */
export function mergeOpencodeExtraOptionRows(
  options: Record<string, unknown>,
  rows: Record<string, string>,
): void {
  const nextRows: Record<string, string> = {};
  for (const [k, v] of Object.entries(rows)) {
    const trimmedKey = k.trim();
    if (trimmedKey && !k.startsWith(OPENCODE_EXTRA_OPTION_DRAFT_PREFIX)) {
      nextRows[trimmedKey] = v;
    }
  }
  // Keys that vanished from the rows were deleted or renamed away. Keep
  // their stored values around: a renamed row's untouched display text is
  // matched against them below to re-home the value with its type.
  const renamedAway: Array<[string, unknown]> = [];
  for (const k of Object.keys(options)) {
    // Own-property check: `k in nextRows` would also match inherited
    // Object.prototype keys such as "constructor" or "toString", keeping
    // rows the user deleted.
    if (
      !isKnownOpencodeOptionKey(k) &&
      !Object.prototype.hasOwnProperty.call(nextRows, k)
    ) {
      renamedAway.push([k, options[k]]);
      delete options[k];
    }
  }
  for (const [k, v] of Object.entries(nextRows)) {
    const existing = options[k];
    if (
      existing !== undefined &&
      formatOpencodeExtraOptionValue(existing) === v
    ) {
      continue;
    }
    // A key unknown to `options` can still be an untouched row, namely a
    // rename: the editor moves the display text to the new key verbatim.
    // Inherit the vanished key's stored value instead of re-parsing the
    // text; same-text vanished keys render identically, so any match has
    // the same display form and usually the same type.
    const source = renamedAway.find(
      ([, stored]) => formatOpencodeExtraOptionValue(stored) === v,
    );
    if (source) {
      options[k] = source[1];
      continue;
    }
    try {
      options[k] = JSON.parse(v);
    } catch {
      options[k] = v;
    }
  }
}
