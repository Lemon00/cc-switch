import type { ReactNode } from "react";
import {
  act,
  cleanup,
  render,
  renderHook,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useUsageQuery } from "@/lib/query/queries";
import { invalidateProviderCaches } from "@/lib/query/providerCache";
import { usageKeys } from "@/lib/query/usageKeys";
import { resetQueriesAfterRestore } from "@/lib/query/invalidation";

const { query } = vi.hoisted(() => ({ query: vi.fn() }));
vi.mock("@/lib/api", () => ({ usageApi: { query } }));

afterEach(cleanup);

describe("script quota identity", () => {
  it.each([
    "provider edit",
    "explicit reset",
    "database restore",
    "ordinary refresh",
  ])(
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
        else if (change === "database restore")
          await resetQueriesAfterRestore(client);
        else await result.current.refetch();
      });
      await waitFor(() =>
        expect(result.current.data).toEqual(
          change === "ordinary refresh" ? success : failure,
        ),
      );
      expect(query).toHaveBeenCalledTimes(2);
      expect(client.getQueryData(otherKey)).toEqual(
        change === "database restore" ? undefined : success,
      );
      unmount();
      client.clear();
    },
  );
});

it("shares one reset listener across twelve disabled cards and releases it on unmount", () => {
  const client = new QueryClient();
  const cache = client.getQueryCache();
  const subscribe = cache.subscribe.bind(cache);
  let unrelated = 0;
  vi.spyOn(cache, "subscribe").mockImplementation((fn) =>
    subscribe((event) => {
      if (event.type === "updated" && event.query.queryKey[0] === "other")
        unrelated++;
      fn(event);
    }),
  );
  function Card({ id }: { id: string }) {
    useUsageQuery(id, "codex", { enabled: false });
    return null;
  }
  const view = render(
    <QueryClientProvider client={client}>
      {Array.from({ length: 12 }, (_, i) => (
        <Card key={i} id={String(i)} />
      ))}
    </QueryClientProvider>,
  );
  client.setQueryData(["other"], 1);
  expect(unrelated).toBe(1);
  view.unmount();
  unrelated = 0;
  client.setQueryData(["other"], 2);
  expect(unrelated).toBe(0);
  client.clear();
});
