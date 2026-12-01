import type { Provider } from "@/types";

/** Display order. Explicit priorities always precede creation time and names. */
export function sortProviderList(
  providers: Record<string, Provider>,
  language = "zh",
): Provider[] {
  const locale =
    language === "zh" ? "zh-CN" : language === "zh-TW" ? "zh-TW" : "en-US";
  return Object.values(providers).sort((a, b) => {
    if (a.sortIndex !== undefined && b.sortIndex !== undefined) {
      if (a.sortIndex !== b.sortIndex) return a.sortIndex - b.sortIndex;
    } else {
      if (a.sortIndex !== undefined) return -1;
      if (b.sortIndex !== undefined) return 1;
    }
    const timeA = a.createdAt ?? 0;
    const timeB = b.createdAt ?? 0;
    // A fixed position for missing timestamps keeps the comparator transitive.
    if (timeA !== timeB) return timeA - timeB;
    return a.name.localeCompare(b.name, locale) || a.id.localeCompare(b.id);
  });
}
