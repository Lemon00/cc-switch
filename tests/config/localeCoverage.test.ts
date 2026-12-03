import { describe, expect, it } from "vitest";
import zh from "@/i18n/locales/zh.json";
// These are client protocol examples, not prose. Use literal expectations, not
// values read back from the very locale under test. Shared key/parameter checks
// for both languages live in i18n/resourceCoverage.test.ts.
describe("Chinese locale", () => {
  it("preserves protocol fields, configuration literals, and commands", () => {
    expect(zh.opencode.extraOptionKeyPlaceholder).toBe("timeout");
    expect(zh.opencode.modelExtraFieldKeyPlaceholder).toBe("variants");
    expect(zh.opencode.modelOptionKeyPlaceholder).toBe("provider");
    expect(zh.opencode.modelOptionValuePlaceholder).toBe(
      '{"order": ["baseten"]}',
    );
    expect(zh.opencode.providerKeyPlaceholder).toBe("my-provider");
    expect(zh.codexConfig.configToml).toBe("config.toml (TOML)");
    expect(zh.providerPreset.plan.aksk).toBe("AKSK");
    expect(zh.mcp.envPlaceholder).toBe("FOO=bar\nHELLO=world");
    expect(zh.mcp.wizard.envPlaceholder).toBe("KEY1=value1\nKEY2=value2");
    expect(zh.skills.searchSource.skillssh).toBe("skills.sh");
    expect(zh.usageScript.fieldRemaining).toContain("• remaining:");
    expect(zh.usageScript.fieldUnit).toContain("• unit:");
    expect(zh.usageScript.fieldTotal).toContain("• total:");
    expect(zh.usageScript.fieldUsed).toContain("• used:");
    expect(zh.usageScript.fieldExtra).toContain("• extra:");
    expect(zh.settings.s3Sync.presets.r2Hint).toContain("auto");
    expect(zh.settings.s3Sync.presets.cosHint).toContain("ap-beijing");
    expect(zh.prompts).not.toHaveProperty("contentPlaceholderHermes");
  });
});
