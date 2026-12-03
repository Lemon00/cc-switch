import {
  useQueryClient,
  type Query,
  type QueryCache,
  type QueryKey,
} from "@tanstack/react-query";
import { useEffect, useRef } from "react";

type Reset = () => void;
interface ResetListeners {
  resets: Map<Query, Set<Reset>>;
  unsubscribe: () => void;
}
const listeners = new WeakMap<QueryCache, ResetListeners>();

/** One listener per cache; only the observers of the removed/reset query are notified. */
function onReset(cache: QueryCache, query: Query, reset: Reset) {
  let group = listeners.get(cache);
  if (!group) {
    const resets = new Map<Query, Set<Reset>>();
    group = {
      resets,
      unsubscribe: cache.subscribe((event) => {
        if (
          event.type === "removed" ||
          (event.type === "updated" &&
            event.action.type === "setState" &&
            event.query.state.data === undefined)
        ) {
          resets.get(event.query)?.forEach((notify) => notify());
        }
      }),
    };
    listeners.set(cache, group);
  }
  let callbacks = group.resets.get(query);
  if (!callbacks) group.resets.set(query, (callbacks = new Set()));
  callbacks.add(reset);
  return () => {
    callbacks.delete(reset);
    if (!callbacks.size) group.resets.delete(query);
    if (!group.resets.size) {
      group.unsubscribe();
      listeners.delete(cache);
    }
  };
}

/** React may batch reset and refetch; clear the observer's snapshot synchronously on reset. */
export function useLastGoodRef<T>(key: QueryKey, empty: boolean) {
  const client = useQueryClient();
  const cache = client.getQueryCache();
  const query = cache.get(
    client.defaultQueryOptions({ queryKey: key }).queryHash,
  );
  const ref = useRef<{ query: typeof query; snap: T | null }>({
    query,
    snap: null,
  });
  if (ref.current.query !== query || empty) ref.current = { query, snap: null };
  useEffect(() => {
    if (query)
      return onReset(cache, query, () => {
        if (ref.current.query === query) ref.current.snap = null;
      });
  }, [cache, query]);
  return ref;
}
