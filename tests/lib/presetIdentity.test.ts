import { describe, expect, it } from "vitest";
import { providerPresets as claudeProviderPresets } from "@/config/claudeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import { agyProviderPresets } from "@/config/agyProviderPresets";
import { opencodeProviderPresets } from "@/config/opencodeProviderPresets";
import { dshProviderPresets } from "@/config/dshProviderPresets";
import { findPreset, type PresetIdentity } from "@/config/presetIdentity";

const catalogs: Record<string, readonly PresetIdentity[]> = {
  claude: claudeProviderPresets,
  codex: codexProviderPresets,
  agy: agyProviderPresets,
  opencode: opencodeProviderPresets,
  dsh: dshProviderPresets,
};

describe("stable preset identity", () => {
  it.each(Object.entries(catalogs))(
    "%s retains identity after filtering and reordering",
    (app, presets) => {
      expect(new Set(presets.map((preset) => preset.id)).size).toBe(
        presets.length,
      );
      expect(presets.every((preset) => preset.id.startsWith(`${app}-`))).toBe(
        true,
      );
      const visible = presets.filter((_, index) => index % 2 === 0).reverse();
      for (const preset of visible) {
        expect(findPreset(visible, preset.id)).toBe(preset);
        expect(findPreset(presets, preset.id)).toBe(preset);
      }
      expect(findPreset(presets, "custom")).toBeUndefined();
    },
  );

  it("resolves the selected descriptor's endpoints after catalog reordering", () => {
    const selected = codexProviderPresets.find(
      (preset) => preset.endpointCandidates?.length,
    );
    expect(selected).toBeDefined();
    expect(
      findPreset([...codexProviderPresets].reverse(), selected!.id)
        ?.endpointCandidates,
    ).toEqual(selected!.endpointCandidates);
  });
});
