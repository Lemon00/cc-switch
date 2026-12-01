import { renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { agyProviderPresets } from "@/config/agyProviderPresets";
import { useProviderCategory } from "@/components/providers/forms/hooks/useProviderCategory";

describe("Antigravity preset categories", () => {
  it("updates categories when moving between official and third-party presets", async () => {
    const official = agyProviderPresets.findIndex(
      (preset) => preset.category === "official",
    );
    const thirdParty = agyProviderPresets.findIndex(
      (preset) => preset.category && preset.category !== "official",
    );
    expect(official).toBeGreaterThanOrEqual(0);
    expect(thirdParty).toBeGreaterThanOrEqual(0);
    const { result, rerender } = renderHook(
      ({ selectedPresetId }) =>
        useProviderCategory({
          appId: "agy",
          preset: agyProviderPresets[Number(selectedPresetId.slice(4))],
          selectedPresetId,
          isEditMode: false,
        }),
      { initialProps: { selectedPresetId: `agy-${official}` } },
    );
    await waitFor(() => expect(result.current.category).toBe("official"));
    rerender({ selectedPresetId: `agy-${thirdParty}` });
    await waitFor(() =>
      expect(result.current.category).toBe(
        agyProviderPresets[thirdParty].category,
      ),
    );
  });
});
