import type { PropsWithChildren } from "react";
import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useUsageCacheBridge } from "@/hooks/useUsageCacheBridge";
import { usageKeys } from "@/lib/query/usageKeys";
import { subscriptionKeys } from "@/lib/query/subscriptionKeys";
import { emitTauriEvent } from "../msw/tauriMocks";

const readers = vi.hoisted(() => ({ script: vi.fn(), subscription: vi.fn() }));
vi.mock("@/lib/api/usage", () => ({
  usageApi: { readSnapshot: readers.script },
}));
vi.mock("@/lib/api/subscription", () => ({
  subscriptionApi: { readSnapshot: readers.subscription },
}));

const clients: QueryClient[] = [];
afterEach(() => {
  clients.splice(0).forEach((client) => client.clear());
  Object.values(readers).forEach((reader) => reader.mockReset());
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

describe.each(["script", "subscription"] as const)(
  "%s usage events",
  (kind) => {
    const key =
      kind === "script"
        ? usageKeys.script("one", "codex")
        : subscriptionKeys.quota("codex");
    const original = { success: true, data: [{ remaining: 97 }], queriedAt: 1 };
    const fresh = { success: true, data: [{ remaining: 12 }], queriedAt: 2 };
    const read = readers[kind];
    function setup() {
      const client = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      clients.push(client);
      const wrapper = ({ children }: PropsWithChildren) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      );
      const view = renderHook(() => useUsageCacheBridge(), { wrapper });
      return { client, ...view };
    }
    const emit = (revision?: string) =>
      emitTauriEvent("usage-cache-updated", {
        kind,
        appType: "codex",
        providerId: "one",
        revision,
        data: original,
      });

    it("reads the validated snapshot instead of the event's old payload", async () => {
      const { client } = setup();
      client.setQueryData(key, original);
      const otherKey = usageKeys.script("one", "claude");
      client.setQueryData(otherKey, original);
      read.mockResolvedValue(fresh);
      await act(async () => {
        emit("20");
      });
      expect(client.getQueryData(key)).toEqual(fresh);
      expect(client.getQueryData(otherKey)).toEqual(original);
      expect(read).toHaveBeenCalledWith(
        ...(kind === "script" ? ["one", "codex", "20"] : ["codex", "20"]),
      );
    });

    it("does not cancel a new identity's read for a delayed event", async () => {
      const { client } = setup();
      const request = deferred<typeof fresh>();
      const pending = client.fetchQuery({
        queryKey: key,
        queryFn: () => request.promise,
      });
      const cancel = vi.spyOn(client, "cancelQueries");
      read.mockResolvedValue(null);
      await act(async () => {
        emit("1");
      });
      expect(read).not.toHaveBeenCalled();
      expect(cancel).not.toHaveBeenCalled();
      await act(async () => {
        request.resolve(fresh);
        await pending;
      });
      await act(async () => {
        emit("1");
      });
      expect(read).toHaveBeenCalledOnce();
      expect(client.getQueryData(key)).toEqual(fresh);
    });

    it("ignores a superseded read when snapshot replies arrive out of order", async () => {
      const { client } = setup();
      client.setQueryData(key, original);
      const older = deferred<typeof original>();
      read.mockReturnValueOnce(older.promise).mockResolvedValueOnce(fresh);
      await act(async () => {
        emit("20");
        emit("21");
      });
      await act(async () => {
        older.resolve(original);
        emit("20");
        emit("21");
      });
      expect(read).toHaveBeenCalledTimes(2);
      expect(client.getQueryData(key)).toEqual(fresh);
    });

    it.each(["reset", "remove", "recreate", "unmount"] as const)(
      "discards a pending snapshot after %s",
      async (action) => {
        const { client, unmount } = setup();
        client.setQueryData(key, original);
        const pending = deferred<typeof fresh>();
        read.mockReturnValue(pending.promise);
        await act(async () => {
          emit("20");
        });
        await act(async () => {
          if (action === "reset") await client.resetQueries({ queryKey: key });
          if (action === "remove" || action === "recreate")
            client.removeQueries({ queryKey: key });
          if (action === "recreate")
            client.setQueryData(key, { success: false });
          if (action === "unmount") unmount();
          pending.resolve(fresh);
        });
        expect(client.getQueryData(key)).toEqual(
          action === "unmount"
            ? original
            : action === "recreate"
              ? { success: false }
              : undefined,
        );
      },
    );

    it("ignores legacy and malformed revisions without reading snapshots", async () => {
      const { client } = setup();
      client.setQueryData(key, fresh);
      await act(async () => {
        for (const revision of [
          undefined,
          "",
          "NaN",
          "-1",
          "1.5",
          "0",
          "18446744073709551616",
          "9".repeat(5000),
        ])
          emit(revision);
      });
      expect(read).not.toHaveBeenCalled();
      expect(client.getQueryData(key)).toEqual(fresh);
    });

    it("does not recreate absent or deleted queries", async () => {
      const { client } = setup();
      await act(async () => {
        emit("20");
      });
      expect(read).not.toHaveBeenCalled();
      expect(client.getQueryCache().getAll()).toHaveLength(0);
    });
  },
);
