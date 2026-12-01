import type { ReactNode } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usagePollingInterval } from "@/lib/query/polling";
import { useUsageQuery } from "@/lib/query/queries";
import { useSubscriptionQuota } from "@/lib/query/subscription";

const { query } = vi.hoisted(() => ({ query: vi.fn() }));
vi.mock("@/lib/api", () => ({ usageApi: { query } }));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: { getQuota: query },
}));

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("usage polling bounds", () => {
  it.each([NaN, Infinity, -Infinity, -1, 0])(
    "disables invalid interval %s",
    (minutes) => {
      expect(usagePollingInterval(minutes)).toBe(false);
    },
  );
  it("keeps normal intervals and bounds persisted u64 values before conversion", () => {
    expect(usagePollingInterval(0.5)).toBe(60_000);
    expect(usagePollingInterval(5)).toBe(300_000);
    expect(usagePollingInterval(2 ** 64)).toBeLessThan(2 ** 31 - 1);
    expect(usagePollingInterval(Number.MAX_VALUE)).toBe(
      usagePollingInterval(2 ** 64),
    );
  });
  it.each(["script", "subscription"])(
    "does not schedule overflowing %s timers",
    async (kind) => {
      vi.useFakeTimers();
      const timer = vi.spyOn(window, "setInterval");
      query.mockReset().mockResolvedValue({ success: true });
      const client = new QueryClient();
      const wrapper = ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      );
      const { unmount } = renderHook<unknown, void>(
        kind === "script"
          ? () => useUsageQuery("id", "claude", { autoQueryInterval: 2 ** 64 })
          : () => useSubscriptionQuota("claude", true, true, 2 ** 64),
        { wrapper },
      );
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(query).toHaveBeenCalledTimes(1);
      expect(timer).toHaveBeenCalled();
      for (const [, delay] of timer.mock.calls) {
        expect(delay).toBeGreaterThanOrEqual(60_000);
        expect(delay).toBeLessThan(2 ** 31 - 1);
      }
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      expect(query).toHaveBeenCalledTimes(1);
      unmount();
      client.clear();
      timer.mockRestore();
    },
  );
});
