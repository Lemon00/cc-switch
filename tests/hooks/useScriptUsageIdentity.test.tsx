import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useUsageQuery } from "@/lib/query/queries";
import { invalidateProviderCaches } from "@/lib/query/providerCache";
import { usageKeys } from "@/lib/query/usageKeys";

const { query } = vi.hoisted(() => ({ query: vi.fn() }));
vi.mock("@/lib/api", () => ({ usageApi: { query } }));

afterEach(cleanup);

describe("script quota identity", () => {
  it.each(["provider edit", "explicit reset", "ordinary refresh"])(
    "%s handles the last successful balance according to its identity",
    async (change) => {
      const client = new QueryClient();
      const success = { success: true, data: [{ remaining: 42, unit: "USD" }] };
      const failure = { success: false, error: "HTTP 503: unavailable" };
      query.mockReset().mockResolvedValue(success);
      const wrapper = ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      );
      const { result, unmount } = renderHook(
        () => useUsageQuery("same-id", "claude"),
        { wrapper },
      );
      await waitFor(() => expect(result.current.data).toEqual(success));
      const otherKey = usageKeys.script("same-id", "codex");
      client.setQueryData(otherKey, success);
      query.mockResolvedValue(failure);
      await act(async () => {
        if (change === "provider edit")
          await invalidateProviderCaches(client, "claude", "update", [
            "same-id",
          ]);
        else if (change === "explicit reset")
          await client.resetQueries({
            queryKey: usageKeys.script("same-id", "claude"),
          });
        else await result.current.refetch();
      });
      await waitFor(() =>
        expect(result.current.data).toEqual(
          change === "ordinary refresh" ? success : failure,
        ),
      );
      expect(query).toHaveBeenCalledTimes(2);
      expect(client.getQueryData(otherKey)).toEqual(success);
      unmount();
      client.clear();
    },
  );
});
