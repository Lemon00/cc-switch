/** Shared field policy for structured objects and bounded diagnostic text. */
const SENSITIVE_KEY_NAMES = new Set([
  "key",
  "apikey",
  "accesskey",
  "secretkey",
  "privatekey",
  "clientsecret",
  "token",
  "authtoken",
  "accesstoken",
  "refreshtoken",
  "idtoken",
  "sessiontoken",
  "sessionid",
  "authorization",
  "auth",
  "bearer",
  "password",
  "passwd",
  "pwd",
  "secret",
  "credential",
  "cookie",
]);

export function isSensitiveLogKey(key: string): boolean {
  const normalized = key
    .toLowerCase()
    .replace(/[^a-z0-9]/g, "")
    .replace(/s$/, "");
  if (SENSITIVE_KEY_NAMES.has(normalized)) return true;
  // Namespaced environment/header fields, such as OPENAI_API_KEY or x-api-key.
  const parts = key.toLowerCase().split(/[_-]+/);
  let suffix = "";
  // The longest policy name is 13 characters; bound suffix construction even
  // when an error contains a very long, attacker-controlled field name.
  for (
    let index = parts.length - 1;
    index >= 0 && suffix.length <= 14;
    index--
  ) {
    suffix = parts[index] + suffix;
    if (SENSITIVE_KEY_NAMES.has(suffix.replace(/s$/, ""))) return true;
  }
  return false;
}

const FIELD_PATTERN =
  /((?:\\?["'])?\b([A-Za-z][A-Za-z0-9_-]*)(?:\\?["'])?\s*[:=]\s*)/g;

function valueEnd(input: string, start: number): number {
  const first = input[start];
  if (first === '"' || first === "'") {
    for (let index = start + 1; index < input.length; index++) {
      if (input[index] === "\\") index++;
      else if (input[index] === first) return index + 1;
    }
    return input.length;
  }
  if (first === "{" || first === "[") {
    const stack: string[] = [];
    let quote = "";
    for (let index = start; index < input.length; index++) {
      const char = input[index];
      if (quote) {
        if (char === "\\") index++;
        else if (char === quote) quote = "";
      } else if (char === '"' || char === "'") quote = char;
      else if (char === "{" || char === "[") stack.push(char);
      else if (char === "}" || char === "]") {
        if (stack.pop() !== (char === "}" ? "{" : "[")) return input.length;
        if (!stack.length) return index + 1;
      }
    }
    return input.length;
  }
  let end = start;
  while (end < input.length && !/[\s"',}\]]/.test(input[end])) end++;
  return end;
}

/** Input is bounded by the logger before scanning. Malformed or encoded values
 * consume the remainder when their boundary cannot be established reliably. */
export function redactNamedLogSecrets(input: string): string {
  FIELD_PATTERN.lastIndex = 0;
  let result = "";
  let cursor = 0;
  let match: RegExpExecArray | null;
  while ((match = FIELD_PATTERN.exec(input))) {
    if (!isSensitiveLogKey(match[2])) continue;
    const start = FIELD_PATTERN.lastIndex;
    const encoded = match[1].includes("\\");
    const end = encoded ? input.length : valueEnd(input, start);
    const quote =
      !encoded && (input[start] === '"' || input[start] === "'")
        ? input[start]
        : "";
    result += input.slice(cursor, start) + quote + "[REDACTED]" + quote;
    cursor = end;
    FIELD_PATTERN.lastIndex = end;
  }
  return result + input.slice(cursor);
}
