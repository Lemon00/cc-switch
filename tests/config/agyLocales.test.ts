import { describe, expect, it } from "vitest";
import en from "@/i18n/locales/en.json";
import zh from "@/i18n/locales/zh.json";
describe("Antigravity locale parity", () => {
  const collect = (node: unknown, path: string, out: string[]) => {
    if (node && typeof node === "object") {
      for (const [key, value] of Object.entries(node)) {
        collect(value, path ? `${path}.${key}` : key, out);
      }
    } else if (/(^|\.)agy/i.test(path)) {
      out.push(path);
    }
    return out;
  };
  const reference = collect(zh, "", []);
  it("has agy keys to compare", () => {
    expect(reference).toEqual(
      expect.arrayContaining([
        "apps.agy",
        "provider.form.agy.modelHelp",
        "sessionManager.agyDeleteHint",
      ]),
    );
  });
  it("defines the same agy keys in English and Chinese", () => {
    const own = new Set(collect(en, "", []));
    expect(own).toEqual(new Set(reference));
    for (const locale of [en, zh]) {
      expect(locale.providerForm.fetchModelsAccessDenied).toContain(
        "{{status}}",
      );
      expect(locale.provider.form.agy.invalidHeader).toContain("{{name}}");
      expect(locale.provider.form.agy.conflictingHeader).toContain("{{name}}");
    }
  });
});
