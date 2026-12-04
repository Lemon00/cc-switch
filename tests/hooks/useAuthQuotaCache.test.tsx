import type { ReactNode } from "react";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { refreshManagedAuthCaches } from "@/lib/query/authCache";
import { invalidateProviderCaches } from "@/lib/query/providerCache";
import { invalidateProfileCaches } from "@/lib/query/profiles";
import {
  useAgyAccountQuota,
  useClaudeAccountQuota,
  useCodexOauthQuotaByAccountId,
  useSubscriptionQuota,
  requestAgyQuotaRefresh,
} from "@/lib/query/subscription";
import type { SubscriptionQuota } from "@/types/subscription";

const mocks = vi.hoisted(() => ({ quota: vi.fn(), snapshot: vi.fn() }));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: {
    getQuota: mocks.quota,
    getCodexOauthQuota: mocks.quota,
    getAgyAccountQuota: mocks.quota,
    getAgyLastQuota: mocks.snapshot,
    getClaudeAccountQuota: mocks.quota,
  },
}));

const success: SubscriptionQuota = {
  tool: "test",
  credentialStatus: "valid",
  credentialMessage: null,
  success: true,
  tiers: [{ name: "old-account", utilization: 80, resetsAt: null }],
  extraUsage: null,
  error: null,
  queriedAt: 1,
};
const unavailable: SubscriptionQuota = {
  ...success,
  success: false,
  tiers: [],
  error: "HTTP 503: temporarily unavailable",
};

function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return { client, wrapper };
}

describe("authentication changes and quota caches", () => {
  beforeEach(() => {
    mocks.quota.mockReset().mockResolvedValue(success);
    mocks.snapshot.mockReset().mockResolvedValue(success);
  });

  it.each([
    ["agy_oauth", undefined, () => useSubscriptionQuota("agy", true, true)],
    ["codex_oauth", "default", () => useCodexOauthQuotaByAccountId(null)],
    [
      "agy_oauth",
      "account",
      () => useAgyAccountQuota("account", { autoQuery: true }),
    ],
    ["claude_official", "account", () => useClaudeAccountQuota("account")],
  ] as const)(
    "does not reuse the previous identity after a fast failed refetch (%s, %s)",
    async (provider, accountId, useQuota) => {
      const { client, wrapper } = setup();
      const { result } = renderHook(useQuota, { wrapper });
      await waitFor(() => expect(result.current.data?.success).toBe(true));
      mocks.quota.mockResolvedValue(unavailable);
      await act(async () =>
        refreshManagedAuthCaches(client, provider, accountId),
      );
      await waitFor(() => expect(result.current.data?.success).toBe(false));
      expect(result.current.data?.tiers).toEqual([]);
      expect(mocks.quota).toHaveBeenCalledTimes(2);
    },
  );

  it("reads Antigravity snapshots on mount and forces native queries only for manual refresh", async () => {
    const { client, wrapper } = setup();
    const { result } = renderHook(
      () => ({
        account: useAgyAccountQuota("account"),
        native: useSubscriptionQuota("agy", true),
      }),
      { wrapper },
    );
    await waitFor(() =>
      expect(
        result.current.account.data?.success &&
          result.current.native.data?.success,
      ).toBe(true),
    );
    expect(mocks.quota).not.toHaveBeenCalled();
    expect(mocks.snapshot).toHaveBeenCalledWith("account");
    expect(mocks.snapshot).toHaveBeenCalledWith();
    await act(async () => {
      await result.current.account.refetch();
    });
    expect(mocks.quota).toHaveBeenLastCalledWith("account", true);
    await act(async () => {
      await result.current.native.refetch();
    });
    expect(mocks.quota).toHaveBeenLastCalledWith("agy", true);
    await act(async () => {
      requestAgyQuotaRefresh(client, "account");
      await client.refetchQueries({
        queryKey: ["agy_oauth", "quota", "account"],
      });
    });
    expect(mocks.quota).toHaveBeenLastCalledWith("account", true);
    expect(mocks.quota).toHaveBeenCalledTimes(3);
    await act(async () => {
      await client.refetchQueries({
        queryKey: ["agy_oauth", "quota", "account"],
      });
    });
    expect(mocks.quota).toHaveBeenCalledTimes(3);
    expect(mocks.snapshot).toHaveBeenCalledTimes(3);
  });

  it("leaves a missing Antigravity snapshot manually refreshable", async () => {
    mocks.snapshot.mockResolvedValue(null);
    const { wrapper } = setup();
    const { result } = renderHook(() => useAgyAccountQuota("account"), {
      wrapper,
    });
    await waitFor(() =>
      expect(result.current.data?.credentialStatus).toBe("not_found"),
    );
    expect(mocks.quota).not.toHaveBeenCalled();
    await act(async () => {
      await result.current.refetch();
    });
    await waitFor(() => expect(result.current.data?.success).toBe(true));
  });

  it("retains last-good data on an ordinary same-account transient failure", async () => {
    const { wrapper } = setup();
    const { result } = renderHook(
      () => useCodexOauthQuotaByAccountId("account"),
      { wrapper },
    );
    await waitFor(() => expect(result.current.data?.success).toBe(true));
    mocks.quota.mockResolvedValue(unavailable);
    await act(async () => {
      await result.current.refetch();
    });
    expect(result.current.data).toEqual(success);
  });

  it.each(["switch", "mode", "update", "live", "profile"] as const)(
    "drops both native and default-account last-good quotas after %s",
    async (change) => {
      const { client, wrapper } = setup();
      const { result, unmount } = renderHook(
        () => ({
          native: useSubscriptionQuota("codex", true),
          defaultAccount: useCodexOauthQuotaByAccountId(null),
        }),
        { wrapper },
      );
      await waitFor(() => {
        expect(result.current.native.data?.success).toBe(true);
        expect(result.current.defaultAccount.data?.success).toBe(true);
      });
      mocks.quota.mockResolvedValue(unavailable);
      await act(async () => {
        if (change === "profile")
          await invalidateProfileCaches(client, "codex");
        else await invalidateProviderCaches(client, "codex", change);
      });
      await waitFor(() => {
        expect(result.current.native.data?.success).toBe(false);
        expect(result.current.defaultAccount.data?.success).toBe(false);
      });
      expect(result.current.native.data?.tiers).toEqual([]);
      expect(result.current.defaultAccount.data?.tiers).toEqual([]);
      expect(mocks.quota).toHaveBeenCalledTimes(4);
      unmount();
      client.clear();
    },
  );

  it("cancels a cold pre-change read so its late result cannot populate the new identity", async () => {
    const { client, wrapper } = setup();
    let resolveOld!: (value: SubscriptionQuota) => void;
    mocks.quota.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveOld = resolve;
        }),
    );
    const { result } = renderHook(() => useCodexOauthQuotaByAccountId(null), {
      wrapper,
    });
    await waitFor(() => expect(mocks.quota).toHaveBeenCalledTimes(1));
    const newQuota = {
      ...success,
      tiers: [{ name: "new-account", utilization: 10, resetsAt: null }],
    };
    mocks.quota.mockResolvedValue(newQuota);
    await act(async () =>
      refreshManagedAuthCaches(client, "codex_oauth", "default"),
    );
    await waitFor(() => expect(result.current.data).toEqual(newQuota));
    await act(async () => resolveOld(success));
    expect(result.current.data).toEqual(newQuota);
  });

  it("resets only the affected account and native/default quota, preserving other scopes", async () => {
    const { client } = setup();
    const affected = [
      ["codex_oauth", "quota", "removed"],
      ["codex_oauth", "quota", "default"],
      ["subscription", "quota", "codex"],
    ];
    const preserved = [
      ["codex_oauth", "quota", "kept"],
      ["agy_oauth", "quota", "removed"],
      ["subscription", "quota", "claude"],
    ];
    for (const key of [...affected, ...preserved])
      client.setQueryData(key, success);
    await refreshManagedAuthCaches(client, "codex_oauth", "removed");
    for (const key of affected)
      expect(client.getQueryData(key)).toBeUndefined();
    for (const key of preserved)
      expect(client.getQueryData(key)).toEqual(success);
    expect(
      client.getQueryState(["managed-auth-status", "codex_oauth"]),
    ).toBeUndefined();
    expect(mocks.quota).not.toHaveBeenCalled();
  });

  it("clears all managed account quotas on logout", async () => {
    const { client } = setup();
    for (const id of ["a", "b", "default"])
      client.setQueryData(["agy_oauth", "quota", id], success);
    await refreshManagedAuthCaches(client, "agy_oauth");
    for (const id of ["a", "b", "default"])
      expect(client.getQueryData(["agy_oauth", "quota", id])).toBeUndefined();
  });
});
