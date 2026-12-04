import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { providersApi } from "@/lib/api/providers";
import { invalidateProviderCaches } from "@/lib/query/providerCache";
import { deleteProviderAndRefresh } from "@/lib/query/providerActions";
import { invalidateProfileCaches } from "@/lib/query/profiles";
import { usageKeys } from "@/lib/query/usageKeys";
import { subscriptionKeys } from "@/lib/query/subscriptionKeys";
const clients: QueryClient[] = [];
function client() {
  const result = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  clients.push(result);
  return result;
}
afterEach(() => {
  clients.splice(0).forEach((value) => value.clear());
  vi.restoreAllMocks();
});
describe("provider cache consistency", () => {
  it("removes only the deleted provider's detail caches", async () => {
    const cache = client();
    vi.spyOn(providersApi, "delete").mockResolvedValue(true);
    vi.spyOn(providersApi, "updateTrayMenu").mockResolvedValue(true);
    const detailKeys = (id: string, app: string) => [
      usageKeys.script(id, app),
      usageKeys.limits(id, app),
      ["providerHealth", id, app],
      ["circuitBreakerStats", id, app],
    ];
    const removed = detailKeys("one", "claude");
    const retained = [
      ...detailKeys("other", "claude"),
      ...detailKeys("one", "codex"),
      usageKeys.detail("one"),
    ];
    for (const key of [...removed, ...retained])
      cache.setQueryData(key, "cached");
    cache.setQueryData(["providers", "claude"], {});
    await deleteProviderAndRefresh(cache, "claude", "one");
    for (const key of removed) expect(cache.getQueryState(key)).toBeUndefined();
    for (const key of retained) expect(cache.getQueryData(key)).toBe("cached");
    expect(cache.getQueryState(["providers", "claude"])?.isInvalidated).toBe(
      true,
    );
  });
  it("does not recreate removed details when a pre-deletion read finishes late", async () => {
    const cache = client();
    const key = usageKeys.script("one", "claude");
    let finish!: (value: string) => void;
    const pending = cache
      .fetchQuery({
        queryKey: key,
        queryFn: () =>
          new Promise<string>((resolve) => {
            finish = resolve;
          }),
      })
      .catch(() => undefined);
    await invalidateProviderCaches(cache, "claude", "delete", ["one"]);
    finish("obsolete usage");
    await pending;
    expect(cache.getQueryState(key)).toBeUndefined();
  });
  it.each(["false", "reject"])(
    "preserves detail caches when deleting the provider returns %s",
    async (outcome) => {
      const cache = client();
      const key = usageKeys.script("one", "claude");
      cache.setQueryData(key, "cached");
      const remove = vi.spyOn(providersApi, "delete");
      if (outcome === "false") {
        remove.mockResolvedValue(false);
        await expect(
          deleteProviderAndRefresh(cache, "claude", "one"),
        ).resolves.toBe(false);
      } else {
        remove.mockRejectedValue("cannot delete");
        await expect(
          deleteProviderAndRefresh(cache, "claude", "one"),
        ).rejects.toBe("cannot delete");
      }
      expect(cache.getQueryData(key)).toBe("cached");
    },
  );
  it.each(["switch", "mode", "update", "profile"] as const)(
    "refreshes the default Claude plan after %s can change the native login",
    async (change) => {
      const cache = client();
      const plan = ["claude_official", "default_plan"];
      const status = ["managed-auth-status", "claude_official"];
      cache.setQueryData(plan, { subscriptionType: "pro" });
      cache.setQueryData(status, { accounts: [] });
      const nativeQuota = subscriptionKeys.quota("claude");
      cache.setQueryData(nativeQuota, { success: true });
      cache.setQueryData(subscriptionKeys.quota("codex"), { success: true });
      const otherAccount = ["claude_official", "quota", "unrelated"];
      cache.setQueryData(otherAccount, { success: true });
      if (change === "profile") await invalidateProfileCaches(cache, "claude");
      else await invalidateProviderCaches(cache, "claude", change);
      expect(cache.getQueryData(plan)).toBeUndefined();
      expect(cache.getQueryState(status)?.isInvalidated).toBe(true);
      expect(cache.getQueryData(nativeQuota)).toBeUndefined();
      expect(
        cache.getQueryState(subscriptionKeys.quota("codex"))?.isInvalidated,
      ).toBe(false);
      expect(cache.getQueryState(otherAccount)?.isInvalidated).toBe(false);
    },
  );
  it.each(["add", "update", "delete"] as const)(
    "refreshes failover views after %s, within the affected app",
    async (change) => {
      const cache = client();
      const keys = [
        ["availableProvidersForFailover", "claude"],
        ["failoverQueue", "claude"],
      ];
      keys.forEach((key) => cache.setQueryData(key, []));
      cache.setQueryData(["failoverQueue", "codex"], []);
      await invalidateProviderCaches(cache, "claude", change);
      keys.forEach((key) =>
        expect(cache.getQueryState(key)?.isInvalidated).toBe(true),
      );
      expect(
        cache.getQueryState(["failoverQueue", "codex"])?.isInvalidated,
      ).toBe(false);
    },
  );
  it.each(["codex", "agy"] as const)(
    "refreshes the native %s quota after switching a provider",
    async (app) => {
      const cache = client();
      const quota = subscriptionKeys.quota(app);
      cache.setQueryData(quota, { success: true });
      cache.setQueryData(subscriptionKeys.quota("claude"), { success: true });
      await invalidateProviderCaches(cache, app, "switch");
      expect(cache.getQueryData(quota)).toBeUndefined();
      expect(
        cache.getQueryState(subscriptionKeys.quota("claude"))?.isInvalidated,
      ).toBe(false);
    },
  );
});

it.each(["switch", "mode", "live"] as const)(
  "invalidates agy account status and late quotas on %s",
  async (change) => {
    const cache = client();
    const key = ["agy_oauth", "quota", "alice"];
    const status = ["managed-auth-status", "agy_oauth"];
    cache.setQueryData(status, { default_account_id: "alice" });
    cache.setQueryData(["codex_oauth", "quota", "bob"], { success: true });
    let finish!: (value: { success: boolean }) => void;
    const pending = cache
      .fetchQuery({
        queryKey: key,
        queryFn: () =>
          new Promise<{ success: boolean }>((resolve) => {
            finish = resolve;
          }),
      })
      .catch(() => undefined);
    await invalidateProviderCaches(cache, "agy", change);
    finish({ success: true });
    await pending;
    expect(cache.getQueryData(key)).toBeUndefined();
    expect(cache.getQueryState(status)?.isInvalidated).toBe(true);
    expect(cache.getQueryData(["codex_oauth", "quota", "bob"])).toEqual({
      success: true,
    });
  },
);
