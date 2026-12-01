/** Curated identity is independent of display order, translated labels and URLs. */
export interface PresetIdentity {
  id: string;
}

export function findPreset<T extends PresetIdentity>(
  presets: readonly T[],
  id: string,
): T | undefined {
  return presets.find((preset) => preset.id === id);
}
