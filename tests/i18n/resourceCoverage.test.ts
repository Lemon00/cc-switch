import { describe, expect, it } from "vitest";
import zh from "@/i18n/locales/zh.json";
import en from "@/i18n/locales/en.json";

function flatten(
  value: Record<string, unknown>,
  prefix = "",
): Record<string, string> {
  return Object.fromEntries(
    Object.entries(value).flatMap(([key, text]) =>
      typeof text === "string"
        ? [[`${prefix}${key}`, text]]
        : Object.entries(
            flatten(text as Record<string, unknown>, `${prefix}${key}.`),
          ),
    ),
  );
}
describe("bilingual resources", () => {
  it("provides every Chinese key in English with matching interpolation parameters", () => {
    const chinese = flatten(zh);
    const english = flatten(en);
    expect(Object.keys(english).sort()).toEqual(Object.keys(chinese).sort());
    const params = (text: string) =>
      [...text.matchAll(/\{\{\s*-?\s*([^},]+)(?:,[^}]+)?\}\}/g)]
        .map((match) => match[1].trim())
        .sort();
    // These call sites supply both locale-specific forms (date/month/day,
    // count/more, and labels with or without spacing).
    const localizedParams: Record<string, [string[], string[]]> = {
      "providerPreset.matchedVersions": [
        ["n", "name"],
        ["more", "name"],
      ],
      "prompts.updatedOn": [["day", "month"], ["date"]],
      "quota.tierLeft": [
        ["labelSp", "value"],
        ["label", "value"],
      ],
      "quota.tierUsedUp": [["labelSp"], ["label"]],
      "quota.tierUsed": [
        ["labelSp", "value"],
        ["label", "value"],
      ],
    };
    const optionalPlaceholders = new Set([
      "providerForm.modelPlaceholder",
      "providerForm.smallModelPlaceholder",
      "providerForm.haikuModelPlaceholder",
    ]);
    for (const [key, text] of Object.entries(chinese)) {
      if (!optionalPlaceholders.has(key)) {
        expect(text.trim(), `zh: ${key}`).not.toBe("");
        expect(english[key].trim(), `en: ${key}`).not.toBe("");
      }
      const localized = localizedParams[key];
      if (localized) expect(params(text), key).toEqual(localized[0]);
      expect(params(english[key]), key).toEqual(localized?.[1] ?? params(text));
    }
  });
});
