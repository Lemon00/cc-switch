import { isPlainObject } from "@/lib/requestOverrides";
const OPENCODE_PROVIDER_DECLARATION_KEYS = [
  "name",
  "package",
  "canonical",
  "env",
  "settings",
  "headers",
  "body",
  "models",
  "npm",
  "options",
  "api",
];

function parseJson(json: string): unknown {
  try {
    return JSON.parse(json);
  } catch {
    return undefined;
  }
}
function isClearlyV2Declaration(
  value: unknown,
): value is Record<string, unknown> {
  if (!isPlainObject(value)) return false;
  const hasV2Field = [
    "package",
    "settings",
    "headers",
    "body",
    "canonical",
  ].some((key) => key in value);
  const hasV1Field = ["npm", "options", "api"].some((key) => key in value);
  return hasV2Field || !hasV1Field;
}

/** Read a declaration from a full config, or return a provider fragment. */
export function getOpencodeProviderDeclaration(
  value: unknown,
  providerId?: string,
): Record<string, unknown> | undefined {
  if (!isPlainObject(value)) return undefined;
  const isProviderDeclaration = OPENCODE_PROVIDER_DECLARATION_KEYS.some(
    (key) => key in value,
  );
  if (
    !isProviderDeclaration &&
    ["provider", "providers"].some((key) => key in value)
  ) {
    if (!providerId) return undefined;
    const native = isPlainObject(value.providers)
      ? value.providers[providerId]
      : undefined;
    const legacy = isPlainObject(value.provider)
      ? value.provider[providerId]
      : undefined;
    if (isPlainObject(native) && (isClearlyV2Declaration(native) || !legacy)) {
      return native;
    }
    return isPlainObject(legacy) ? legacy : undefined;
  }
  return value;
}
export function isNativeOpencodeConfig(
  json: string,
  providerId?: string,
  sourceFormat?: "v1" | "v2",
): boolean {
  return (
    getOpencodeProviderFormat(parseJson(json), providerId, sourceFormat) ===
    "v2"
  );
}
export function getOpencodeProviderFormat(
  value: unknown,
  providerId?: string,
  sourceFormat?: "v1" | "v2",
): "v1" | "v2" | undefined {
  const declaration = getOpencodeProviderDeclaration(value, providerId);
  if (!declaration) return undefined;
  if (isPlainObject(value) && providerId) {
    if (
      isPlainObject(value.providers) &&
      value.providers[providerId] === declaration
    ) {
      return "v2";
    }
    if (
      isPlainObject(value.provider) &&
      value.provider[providerId] === declaration
    ) {
      return "v1";
    }
  }
  const hasV1 = ["npm", "options", "api"].some((key) => key in declaration);
  const hasV2 = ["package", "settings", "headers", "body", "canonical"].some(
    (key) => key in declaration,
  );
  if (hasV1 && !hasV2) return "v1";
  if (hasV2 && !hasV1) return "v2";
  return sourceFormat ?? "v2";
}
export function getOpencodeProviderOptions(
  value: unknown,
  providerId?: string,
  sourceFormat?: "v1" | "v2",
): Record<string, unknown> | undefined {
  const declaration = getOpencodeProviderDeclaration(value, providerId);
  const format = getOpencodeProviderFormat(value, providerId, sourceFormat);
  const options =
    format === "v1" ? declaration?.options : declaration?.settings;
  return isPlainObject(options) ? options : undefined;
}
/** A declaration that does not rely on a built-in definition names a package
 * and at least one model.
 */
export function hasOpencodeDefinition(declaration: unknown): boolean {
  if (!getOpencodeProviderDeclaration(declaration)) return false;
  if (!isPlainObject(declaration)) return false;
  const pkg = declaration.package ?? declaration.npm;
  const { models } = declaration;
  return (
    typeof pkg === "string" &&
    pkg.trim() !== "" &&
    isPlainObject(models) &&
    Object.values(models).some(
      (model) => isPlainObject(model) && model.disabled !== true,
    )
  );
}
/** A pasted full config holds the declaration under
 * `providers.<id>`, where the backend also takes it from.
 */
export function hasNativeOpencodeDefinition(
  json: string,
  providerId: string,
): boolean {
  return hasOpencodeDefinition(
    getOpencodeProviderDeclaration(parseJson(json), providerId),
  );
}
/** Models a stored provider declares, read from the fragment the backend
 * writes: settings may hold a full config with the declaration under
 * `providers.<id>`.
 */
export function getOpencodeDeclaredModels(
  providerId: string,
  settingsConfig: unknown,
): {
  id: string;
  name?: string;
}[] {
  const declaration = getOpencodeProviderDeclaration(
    settingsConfig,
    providerId,
  );
  const models = isPlainObject(declaration) ? declaration.models : undefined;
  if (!isPlainObject(models)) return [];
  return (
    Object.entries(models)
      // 原生声明可以 `disabled: true` 关掉某个模型，不能拿它当默认
      .filter(
        ([id, model]) =>
          id.trim() && !(isPlainObject(model) && model.disabled === true),
      )
      .map(([id, model]) => ({
        id,
        name:
          isPlainObject(model) && typeof model.name === "string"
            ? model.name
            : undefined,
      }))
  );
}
