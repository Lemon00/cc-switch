import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export interface RoutingPolicy {
  revision: string;
  schemaVersion: 1;
  strategy: "round_robin" | "priority";
  sessionAffinity: boolean;
  priority: string[];
}
export interface RoutingDecision {
  schemaVersion: number;
  strategy: string;
  pool: string;
  affinity: string;
  candidates: { providerId: string; reason: string }[];
  order: string[];
  selectedProvider?: string | null;
  stopReason?: string | null;
}
export const routingApi = {
  get: (app: AppId) => invoke<RoutingPolicy>("get_aggregation_policy", { app }),
  save: (app: AppId, { revision, ...policy }: RoutingPolicy) =>
    invoke<void>("set_aggregation_policy", { app, policy, revision }),
};
