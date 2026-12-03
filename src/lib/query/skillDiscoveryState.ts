import type { QueryClient } from "@tanstack/react-query";
import { removeLocalCache } from "@/lib/localCache";

export const DISCOVER_CACHE_KEY = "skills.discoverable.v1";
export const DISCOVERABLE_QUERY_KEY = ["skills", "discoverable"] as const;

interface SkillDiscoveryState {
  revalidated: boolean;
  forceNext: boolean;
  generation: number;
  restoreGeneration: number;
  mutationSequence: number;
  repoMutations: Map<string, number>;
}

const states = new WeakMap<QueryClient, SkillDiscoveryState>();

export function skillDiscoveryState(client: QueryClient): SkillDiscoveryState {
  let state = states.get(client);
  if (!state) {
    state = {
      revalidated: false,
      forceNext: false,
      generation: 0,
      restoreGeneration: 0,
      mutationSequence: 0,
      repoMutations: new Map(),
    };
    states.set(client, state);
  }
  return state;
}

export function resetSkillDiscoveryState(client: QueryClient) {
  const state = skillDiscoveryState(client);
  state.revalidated = false;
  state.forceNext = false;
  state.generation += 1;
  state.restoreGeneration += 1;
  state.repoMutations.clear();
  removeLocalCache(DISCOVER_CACHE_KEY);
}
