import type { AppId } from "@/lib/api/types";
import type { ProviderCategory } from "@/types";
interface UseProviderCategoryProps {
  appId: AppId;
  selectedPresetId: string | null;
  isEditMode: boolean;
  initialCategory?: ProviderCategory;
  preset?: { category?: ProviderCategory; isOfficial?: boolean } | null;
}
/** The selected preset owns its category; no mirrored state or preset imports. */
export function useProviderCategory({
  appId,
  selectedPresetId,
  isEditMode,
  initialCategory,
  preset,
}: UseProviderCategoryProps) {
  const category = isEditMode
    ? initialCategory
    : selectedPresetId === "custom"
      ? "custom"
      : preset?.category ||
        ((appId === "claude" || appId === "codex") && preset?.isOfficial
          ? "official"
          : undefined);
  return { category };
}
