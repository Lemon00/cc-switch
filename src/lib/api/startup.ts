import { invoke } from "@tauri-apps/api/core";

export interface ConfigLoadErrorPayload {
  path?: string;
  error?: string;
  /** "db_version_too_new" 表示数据库版本过新，渲染应用内升级恢复界面 */
  kind?: string;
  db_version?: number;
  supported_version?: number;
}
export const startupApi = {
  initError: () => invoke<ConfigLoadErrorPayload | null>("get_init_error"),
  migrationResult: () => invoke<boolean>("get_migration_result"),
  skillsMigrationResult: () =>
    invoke<{ count: number; error?: string } | null>(
      "get_skills_migration_result",
    ),
  availableUpdate: () => invoke<string | null>("check_app_update_available"),
};
