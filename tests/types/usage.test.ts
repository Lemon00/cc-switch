import { describe, expect, it } from "vitest";
import {
  getCacheWriteAvailability,
  getFreshInputTokens,
  isNonNegativeDecimalString,
} from "@/types/usage";
describe("getCacheWriteAvailability", () => {
  it("rejects prices outside the backend calculation range", () => {
    expect(isNonNegativeDecimalString("1000000000000")).toBe(false);
    expect(isNonNegativeDecimalString("79228162514264337593543950335")).toBe(
      false,
    );
    expect(isNonNegativeDecimalString("0.000001")).toBe(true);
    expect(isNonNegativeDecimalString("0")).toBe(true);
  });
  it("distinguishes cache-write support across fixed protocols", () => {
    expect(getCacheWriteAvailability(["claude"], 0)).toBe("ok");
    expect(getCacheWriteAvailability(["opencode", "dsh", "agy"], 0)).toBe("ok");
    expect(getCacheWriteAvailability(["codex"], 0)).toBe("na");
    expect(getCacheWriteAvailability(["codex"], 600)).toBe("ok");
    expect(getCacheWriteAvailability(["claude", "codex"], 0)).toBe("partial");
    expect(getCacheWriteAvailability([], 0)).toBe("ok");
  });
  it.each([
    ["TOTAL", 100],
    ["LEGACY", 700],
    ["FRESH", 1000],
    ["all cached", 0],
  ] as const)(
    "uses the database's %s fresh-input value",
    (_kind, freshInputTokens) => {
      expect(
        getFreshInputTokens({
          appType: "codex",
          inputTokens: 1000,
          cacheReadTokens: 300,
          freshInputTokens,
        }),
      ).toBe(freshInputTokens);
    },
  );
});
