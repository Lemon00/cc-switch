import { QueryClient, QueryObserver } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  invalidateQueriesAfterChange,
  resetQueriesAfterRestore,
} from "@/lib/query/invalidation";
import { invalidateProfileCaches } from "@/lib/query/profiles";
const clients: QueryClient[] = [];
afterEach(() => clients.splice(0).forEach((client) => client.clear()));
describe("queries after persisted changes", () => {
  it.each(["restore", "profile", "sort"])(
    "%s discards a cold read started before the write",
    async (change) => {
      const client = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      clients.push(client);
      const key = ["providers", "codex"];
      let finishOld!: (value: string) => void;
      let calls = 0;
      const observer = new QueryObserver(client, {
        queryKey: key,
        queryFn: () =>
          ++calls === 1
            ? new Promise<string>((resolve) => {
                finishOld = resolve;
              })
            : Promise.resolve("after-change"),
      });
      const off = observer.subscribe(() => {});
      client.setQueryData(["providers", "claude"], "unrelated");
      const refreshing =
        change === "profile"
          ? invalidateProfileCaches(client, "codex")
          : change === "restore"
            ? resetQueriesAfterRestore(client)
            : invalidateQueriesAfterChange(
                client,
                change === "sort" ? { queryKey: key } : {},
              );
      finishOld("before-change");
      await refreshing;
      expect(client.getQueryData(key)).toBe("after-change");
      expect(calls).toBe(2);
      if (change !== "restore") {
        expect(
          client.getQueryState(["providers", "claude"])?.isInvalidated,
        ).toBe(false);
      }
      off();
    },
  );
  it("invalidates inactive restored data without making eager requests", async () => {
    const client = new QueryClient();
    clients.push(client);
    client.setQueryData(["prompts"], "old");
    const read = vi.fn().mockResolvedValue("restored");
    const observer = new QueryObserver(client, {
      queryKey: ["prompts"],
      queryFn: read,
      staleTime: Infinity,
    });
    await resetQueriesAfterRestore(client);
    expect(client.getQueryData(["prompts"])).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
    const off = observer.subscribe(() => {});
    await client.refetchQueries({ queryKey: ["prompts"] });
    expect(client.getQueryData(["prompts"])).toBe("restored");
    off();
  });

  it("clears disabled identity data and does not restore it when the new read fails", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    clients.push(client);
    const key = ["usage", "script", "same-id", "codex"];
    client.setQueryData(key, "old-account");
    const read = vi.fn().mockRejectedValue(new Error("unavailable"));
    const observer = new QueryObserver(client, {
      queryKey: key,
      queryFn: read,
      enabled: false,
    });
    const off = observer.subscribe(() => {});
    await resetQueriesAfterRestore(client);
    expect(client.getQueryData(key)).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
    await observer.refetch();
    expect(observer.getCurrentResult().isError).toBe(true);
    expect(observer.getCurrentResult().data).toBeUndefined();
    off();
  });
});
