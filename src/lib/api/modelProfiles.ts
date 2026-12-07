import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";
export interface ModelVerification {
  testedAt: number;
  success: boolean;
  scope: string;
  protocol: string;
  current: boolean;
  detail: string;
}
export interface ModelProfile {
  model: string;
  displayName: string;
  protocol: string;
  evidence: {
    field: string;
    value: unknown;
    source: string;
    observedAt: number | null;
    stale: boolean;
  }[];
  limitations: string[];
  verification: ModelVerification | null;
}
export interface ModelProfileReport {
  schemaVersion: number;
  revision: string;
  app: AppId;
  providerId: string;
  models: ModelProfile[];
  catalogUpdatedAt: number | null;
  textVerificationAvailable: boolean;
}
export const modelProfilesApi = {
  get: (app: AppId, providerId: string) =>
    invoke<ModelProfileReport>("get_model_profiles", { app, providerId }),
  apply: (app: AppId, providerId: string, revision: string) =>
    invoke<void>("apply_model_suggestions", { app, providerId, revision }),
  verify: (app: AppId, providerId: string, model: string) =>
    invoke<ModelVerification>("verify_model_text", { app, providerId, model }),
};
