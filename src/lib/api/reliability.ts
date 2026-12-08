import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";

export type ReportText =
  | string
  | {
      key: string;
      text: string;
      params?: Record<string, string | number | boolean>;
    };

export type ConfigurationAction =
  | {
      kind: "mode";
      app: AppId;
      target: "direct" | "route" | "aggregation";
      providerId: string | null;
    }
  | { kind: "provider"; app: AppId; providerId: string }
  | { kind: "recover"; app: AppId };

export interface ConfigurationPlan {
  schemaVersion: number;
  revision: string;
  action: ConfigurationAction;
  files: string[];
  fields: ReportText[];
  effects: ReportText[];
}

export interface OperationReport {
  schemaVersion: number;
  status: string;
  steps: { resource: string; status: string; detail: string | null }[];
  safetyBackup: string | null;
  recoveryAvailable: boolean;
}

export interface DiagnosticReport {
  schemaVersion: number;
  app: AppId;
  generatedAt: string;
  revision: string;
  readOnly: boolean;
  configPaths: string[];
  checks: {
    code: string;
    stage: string;
    status: "ok" | "warning" | "error" | "unknown";
    summary: ReportText;
    evidence: ReportText[];
    actions: string[];
  }[];
}

export interface RestorePlan {
  schemaVersion: number;
  revision: string;
  backup: {
    filename: string;
    fingerprint: string;
    schemaVersion: number;
    providers: number;
    mcpServers: number;
    prompts: number;
  };
  effects: ReportText[];
}

export const reliabilityApi = {
  diagnose: (app: AppId): Promise<DiagnosticReport> =>
    invoke("diagnose_configuration", { app }),
  exportReport: (app: AppId): Promise<DiagnosticReport> =>
    invoke("export_configuration_diagnostics", { app }),
  preview: (action: ConfigurationAction): Promise<ConfigurationPlan> =>
    invoke("preview_configuration", { action }),
  apply: (plan: ConfigurationPlan): Promise<OperationReport> =>
    invoke("apply_configuration_plan", { plan }),
  previewRestore: (filename: string): Promise<RestorePlan> =>
    invoke("preview_backup_restore", { filename }),
  restore: (plan: RestorePlan): Promise<OperationReport> =>
    invoke("apply_backup_restore", { plan }),
  generation: (): Promise<string> => invoke("configuration_restore_generation"),
  refreshExternalRestore: (): Promise<void> =>
    invoke("refresh_external_restore"),
};
