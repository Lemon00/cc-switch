use serde::{Deserialize, Serialize};

use crate::database::{backup::BackupPreview, Database};
use crate::live::engine::sha256_hex;
use crate::{AppState, AppType};

use super::configuration_plan::{file_revision, OperationReport};
use super::report_text::ReportText;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePlan {
    pub schema_version: u32,
    pub revision: String,
    pub backup: BackupPreview,
    pub effects: Vec<ReportText>,
}

fn revision(state: &AppState) -> Result<String, String> {
    let mut snapshots = Vec::new();
    for app in AppType::all() {
        // The current rows are the data being repaired. Fingerprint their raw
        // database representation below instead of requiring valid provider JSON.
        snapshots.push(file_revision(&app)?);
    }
    snapshots.push(
        state
            .db
            .configuration_fingerprint()
            .map_err(|_| "无法创建当前配置快照")?,
    );
    Ok(sha256_hex(
        &serde_json::to_vec(&snapshots).map_err(|error| error.to_string())?,
    ))
}

pub fn preview(state: &AppState, filename: &str) -> Result<RestorePlan, String> {
    let _dataset = crate::dataset::read().map_err(|error| error.to_string())?;
    super::diagnostics::refresh_settings()?;
    if super::diagnostics::read_live_state()?
        .apps
        .values()
        .any(|entry| entry.pending.is_some())
    {
        return Err("存在未完成的客户端配置操作，请先恢复该操作再恢复数据库".into());
    }
    let before = revision(state)?;
    let backup = Database::preview_backup(filename)
        .map_err(|error| crate::diagnostic_text(&error.to_string()))?;
    if revision(state)? != before {
        return Err("生成恢复预览时配置发生变化，请重试".into());
    }
    Ok(RestorePlan {
        schema_version: 1,
        revision: before,
        backup,
        effects: vec![
            ReportText::message(
                "effect.safety_backup",
                "恢复前保存当前数据库的一致性备份；保留被选中的源备份",
            ),
            ReportText::message(
                "effect.replace_database",
                "覆盖数据库中的供应商、MCP、Skills、提示词、设置与用量记录",
            ),
            ReportText::message(
                "effect.project_restore",
                "按现有设备目录和模式重新同步客户端配置、提示词及价格缓存；逐项报告结果",
            ),
            ReportText::message(
                "effect.backup_scope",
                "数据库备份不包含完整客户端目录、会话正文或技能文件内容",
            ),
        ],
    })
}

pub fn project_after_restore(state: &AppState) -> OperationReport {
    let mut report = OperationReport::new();
    let mut record = |resource: &str, result: Result<(), String>| match result {
        Ok(()) => report.step(resource, "completed", None),
        Err(error) => {
            report.status = "partial".into();
            report.step(resource, "failed", Some(&error));
        }
    };
    record(
        "outbound_proxy",
        crate::startup::reload_outbound_http(&state.db),
    );
    record(
        "client_configuration",
        crate::ProviderService::sync_current_to_live(state).map_err(|error| error.to_string()),
    );
    record(
        "prompts",
        super::PromptService::sync_all_to_live(state).map_err(|error| error.to_string()),
    );
    record(
        "model_pricing",
        super::model_pricing::sync_local_model_pricing(&state.db)
            .map(|_| ())
            .map_err(|error| error.to_string()),
    );
    record(
        "settings_cache",
        crate::settings::refresh_settings_read_only().map_err(|error| error.to_string()),
    );
    record(
        "log_configuration",
        state
            .db
            .get_log_config()
            .map(|config| log::set_max_level(config.to_level_filter()))
            .map_err(|error| error.to_string()),
    );
    state.usage_cache.invalidate_all();
    report
}

/// Refresh process-local state before accepting work against an externally
/// restored database. Callers must retry failures without advancing generation.
pub fn refresh_runtime(db: &Database) -> Result<(), String> {
    let _dataset = crate::dataset::read().map_err(|error| error.to_string())?;
    crate::settings::refresh_settings_read_only().map_err(|error| error.to_string())?;
    crate::startup::reload_outbound_http(db)?;
    db.invalidate_state_after_replacement();
    log::set_max_level(
        db.get_log_config()
            .map_err(|error| error.to_string())?
            .to_level_filter(),
    );
    Ok(())
}

pub fn restore(state: &AppState, plan: &RestorePlan) -> OperationReport {
    let _sync = match super::sync_protocol::sync_mutex().try_lock() {
        Ok(guard) => guard,
        Err(_) => {
            return OperationReport::failed(
                "database",
                "conflict",
                "同步或恢复正在进行，请稍后重试",
            )
        }
    };
    let _dataset = match crate::dataset::restore() {
        Ok(guard) => guard,
        Err(error) => return OperationReport::failed("database", "conflict", &error.to_string()),
    };
    if plan.schema_version != 1 || revision(state).as_deref() != Ok(plan.revision.as_str()) {
        return OperationReport::failed(
            "database",
            "conflict",
            "当前配置已在预览后变化，请重新预览；本次未恢复",
        );
    }
    let restored = {
        let _skills = super::skill::skill_state_write_guard();
        state
            .db
            .restore_from_backup_checked(&plan.backup.filename, &plan.backup.fingerprint)
    };
    let safety_backup = match restored {
        Ok(backup) => backup,
        Err(error) => return OperationReport::failed("database", "failed", &error.to_string()),
    };
    let mut report = project_after_restore(state);
    report.steps.insert(
        0,
        super::configuration_plan::OperationStep {
            resource: "database".into(),
            status: "completed".into(),
            detail: None,
        },
    );
    report.safety_backup = Some(format!("{safety_backup}.db"));
    if let Err(error) =
        crate::config::write_text_file(&generation_path(), &uuid::Uuid::new_v4().to_string())
    {
        report.status = "partial".into();
        report.step("restore_notification", "failed", Some(&error.to_string()));
    }
    report.recovery_available = super::diagnostics::read_live_state()
        .ok()
        .is_some_and(|live| live.apps.values().any(|entry| entry.pending.is_some()));
    report
}

fn generation_path() -> std::path::PathBuf {
    crate::config::get_app_config_dir().join("restore-generation")
}

pub fn generation() -> String {
    std::fs::read_to_string(generation_path())
        .ok()
        .filter(|value| uuid::Uuid::parse_str(value).is_ok())
        .unwrap_or_default()
}
