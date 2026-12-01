import type {
  InvalidateQueryFilters,
  QueryClient,
  QueryKey,
} from "@tanstack/react-query";
import { matchQuery } from "@tanstack/react-query";
/** Discard pre-write reads, including initial requests with no cached data. */
export async function invalidateQueriesAfterChange(
  client: QueryClient,
  filters: InvalidateQueryFilters = {},
) {
  await client.cancelQueries(filters);
  await client.invalidateQueries(filters);
}

/** Drop identity-derived data and last-good values before reading a new identity. */
export async function resetQueriesAfterIdentityChange(
  client: QueryClient,
  keys: readonly QueryKey[],
) {
  if (!keys.length) return;
  const filters: InvalidateQueryFilters = {
    predicate: (query) =>
      keys.some((queryKey) => matchQuery({ queryKey }, query)),
  };
  await client.cancelQueries(filters);
  await client.resetQueries(filters);
}
