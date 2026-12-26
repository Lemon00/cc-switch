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
];

function parseJson(json: string): unknown {
  try {
    return JSON.parse(json);
  } catch {
    return undefined;
  }
}
/**
 * Read a declaration from a full config, or return a provider fragment.
 * Keep this contract aligned with Rust `opencode_config::provider_fragment`:
 * structural declaration keys win over extension keys like `options` or a string
 * `provider`; only objects without declaration keys extract `providers.<id>` or
 * reject a bare legacy `provider` root.
 */
export function getOpencodeProviderDeclaration(
  value: unknown,
  providerId?: string,
): Record<string, unknown> | undefined {
  if (!isPlainObject(value)) return undefined;
  if ("npm" in value || "api" in value) return undefined;
  const isProviderDeclaration = OPENCODE_PROVIDER_DECLARATION_KEYS.some(
    (key) => key in value,
  );
  if (isProviderDeclaration) return value;
  if ("providers" in value) {
    if (!providerId) return undefined;
    const native =
      isPlainObject(value.providers) &&
      Object.prototype.hasOwnProperty.call(value.providers, providerId)
        ? value.providers[providerId]
        : undefined;
    if (!isPlainObject(native) || "npm" in native || "api" in native) {
      return undefined;
    }
    return native;
  }
  if ("provider" in value) return undefined;
  return value;
}
export function isNativeOpencodeConfig(
  json: string,
  providerId?: string,
): boolean {
  return (
    getOpencodeProviderDeclaration(parseJson(json), providerId) !== undefined
  );
}
export function getOpencodeProviderOptions(
  value: unknown,
  providerId?: string,
): Record<string, unknown> | undefined {
  const declaration = getOpencodeProviderDeclaration(value, providerId);
  const options = declaration?.settings;
  return isPlainObject(options) ? options : undefined;
}
/** A declaration that does not rely on a built-in definition names a package
 * and at least one model.
 */
export function hasOpencodeDefinition(declaration: unknown): boolean {
  if (!getOpencodeProviderDeclaration(declaration)) return false;
  if (!isPlainObject(declaration)) return false;
  const pkg = declaration.package;
  const { models } = declaration;
  return (
    typeof pkg === "string" &&
    pkg.trim() !== "" &&
    isPlainObject(models) &&
    Object.entries(models).some(
      ([id, model]) =>
        id.trim() && isPlainObject(model) && model.disabled !== true,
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
          id.trim() && isPlainObject(model) && model.disabled !== true,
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
