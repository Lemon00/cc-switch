use serde_json::{json, Value};

use crate::error::AppError;
use crate::services::{model_pricing, PromptService, ProviderService};
use crate::settings;
use crate::store::AppState;

type PostSyncResult = Result<Result<(), AppError>, String>;

async fn run_blocking_with_sync_guard<T, F>(
    guard: tokio::sync::MutexGuard<'static, ()>,
    operation: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || {
        // A started blocking task outlives cancellation of its async waiter.
        // Keep exclusion until the actual disk work (including projection) ends.
        let _guard = guard;
        operation()
    })
    .await
    .map_err(|error| error.to_string())
}

pub(crate) async fn run_blocking_with_sync_lock<T, F>(operation: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let guard = crate::services::sync_protocol::sync_mutex().lock().await;
    run_blocking_with_sync_guard(guard, operation).await
}

/// Suppress upload echoes only during download, then project under the same lock.
/// Projection failure is reported separately because the restore already committed.
pub(crate) async fn run_download_with_sync_lock<B, T, Download, Project>(
    download: Download,
    project: Project,
) -> Result<(T, PostSyncResult), AppError>
where
    B: crate::services::auto_sync::AutoSyncBackend,
    Download: std::future::Future<Output = Result<T, AppError>>,
    Project: FnOnce() -> Result<(), AppError> + Send + 'static,
{
    let guard = crate::services::sync_protocol::sync_mutex().lock().await;
    let permit = cc_switch_core::dataset::restore_permit()?;
    let result = {
        let _suppression = crate::services::auto_sync::SuppressionGuard::<B>::new();
        cc_switch_core::dataset::in_restore(&permit, download).await?
    };
    let projection = run_blocking_with_sync_guard(guard, move || {
        cc_switch_core::dataset::project_restored(permit, project)
    })
    .await;
    Ok((result, projection))
}

pub(crate) fn run_post_import_sync(app_state: &AppState) -> Result<(), AppError> {
    let mut failures = Vec::new();

    if let Err(error) = super::global_proxy::reload_proxy_from_database(&app_state.db) {
        failures.push(format!("outbound proxy: {error}"));
    }

    if let Err(error) = ProviderService::sync_current_to_live(app_state) {
        failures.push(format!("live configuration: {error}"));
    }
    if let Err(error) = PromptService::sync_all_to_live(app_state) {
        failures.push(format!("prompts: {error}"));
    }
    if let Err(error) = model_pricing::sync_local_model_pricing(&app_state.db) {
        failures.push(format!("model pricing: {error}"));
    }
    if let Err(error) = settings::reload_settings() {
        failures.push(format!("settings cache: {error}"));
    }

    match app_state.db.get_log_config() {
        Ok(log_config) => log::set_max_level(log_config.to_level_filter()),
        Err(error) => {
            log::set_max_level(log::LevelFilter::Info);
            failures.push(format!("runtime log level: {error}"));
        }
    }
    app_state.usage_cache.invalidate_all();

    if failures.is_empty() {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "部分导入后同步失败: {}",
            failures.join("; ")
        )))
    }
}

fn post_sync_warning<E: std::fmt::Display>(err: E) -> String {
    AppError::localized(
        "sync.post_operation_sync_failed",
        format!("后置同步状态失败: {err}"),
        format!("Post-operation synchronization failed: {err}"),
    )
    .to_string()
}

pub(crate) fn post_sync_warning_from_result(
    result: Result<Result<(), AppError>, String>,
) -> Option<String> {
    match result {
        Ok(Ok(())) => None,
        Ok(Err(err)) => Some(post_sync_warning(err)),
        Err(err) => Some(post_sync_warning(err)),
    }
}

pub(crate) fn attach_warning(mut value: Value, warning: Option<String>) -> Value {
    if let Some(message) = warning {
        if let Some(obj) = value.as_object_mut() {
            obj.insert("warning".to_string(), Value::String(message));
        }
    }
    value
}

pub(crate) fn success_payload_with_warning(backup_id: String, warning: Option<String>) -> Value {
    attach_warning(
        json!({
            "success": true,
            "message": "SQL imported successfully",
            "backupId": backup_id
        }),
        warning,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        attach_warning, post_sync_warning_from_result, run_blocking_with_sync_lock,
        run_download_with_sync_lock,
    };
    use crate::services::auto_sync::AutoSyncBackend;
    use crate::services::sync_protocol::sync_mutex;
    use serde_json::json;
    use std::time::Duration;

    #[tokio::test]
    async fn cancelled_restore_waiter_does_not_release_a_running_workers_lock() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let waiter = tokio::spawn(run_blocking_with_sync_lock(move || {
            started_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        }));
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .unwrap()
            .unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(sync_mutex().try_lock().is_err());
        release_tx.send(()).unwrap();
        let _guard = tokio::time::timeout(Duration::from_secs(2), sync_mutex().lock())
            .await
            .expect("completed worker must release the lock");
    }

    #[tokio::test]
    async fn cancelling_a_restore_waiting_for_the_lock_never_starts_disk_work() {
        let guard = sync_mutex().lock().await;
        let entered = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let entered_in_worker = entered.clone();
        let operation = run_blocking_with_sync_lock(move || {
            entered_in_worker.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        assert!(tokio::time::timeout(Duration::from_millis(30), operation)
            .await
            .is_err());
        drop(guard);
        assert!(!entered.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn blocking_failure_and_panic_release_the_lock() {
        let result = run_blocking_with_sync_lock(|| Err::<(), _>("disk failure"))
            .await
            .unwrap();
        assert_eq!(result, Err("disk failure"));
        assert!(run_blocking_with_sync_lock(|| panic!("worker panic"))
            .await
            .is_err());
        assert_eq!(run_blocking_with_sync_lock(|| 42).await.unwrap(), 42);
    }

    async fn assert_cancelled_projection_keeps_lock<B: AutoSyncBackend>() {
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let waiter = tokio::spawn(run_download_with_sync_lock::<B, _, _, _>(
            async {
                assert!(crate::services::auto_sync::is_suppressed::<B>());
                assert!(cc_switch_core::dataset::read().is_ok());
                Ok(())
            },
            move || {
                assert!(!crate::services::auto_sync::is_suppressed::<B>());
                assert!(cc_switch_core::dataset::read().is_ok());
                started_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            },
        ));
        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .unwrap()
            .unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(sync_mutex().try_lock().is_err());
        assert!(cc_switch_core::dataset::read().is_err());
        release_tx.send(()).unwrap();
        let _guard = tokio::time::timeout(Duration::from_secs(2), sync_mutex().lock())
            .await
            .expect("projection must release the lock after finishing");
        assert!(cc_switch_core::dataset::read().is_ok());
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn cancelled_webdav_projection_keeps_lock() {
        assert_cancelled_projection_keeps_lock::<crate::services::webdav_auto_sync::WebDavAutoSync>().await;
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn cancelled_s3_projection_keeps_lock() {
        assert_cancelled_projection_keeps_lock::<crate::services::s3_auto_sync::S3AutoSync>().await;
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn failed_download_skips_projection_and_projection_failure_keeps_restore_success() {
        use crate::error::AppError;
        use crate::services::webdav_auto_sync::WebDavAutoSync;
        let failed = run_download_with_sync_lock::<WebDavAutoSync, _, _, _>(
            async { Err::<(), _>(AppError::Message("download failed".into())) },
            || panic!("failed download must not project"),
        )
        .await;
        assert!(failed.is_err());
        assert!(!crate::services::auto_sync::is_suppressed::<WebDavAutoSync>());
        let (restored, projection) = run_download_with_sync_lock::<WebDavAutoSync, _, _, _>(
            async { Ok("restored") },
            || Err(AppError::Message("projection failed".into())),
        )
        .await
        .unwrap();
        assert_eq!(restored, "restored");
        assert!(post_sync_warning_from_result(projection)
            .unwrap()
            .contains("projection failed"));
    }

    #[test]
    #[serial_test::serial]
    fn restored_database_refreshes_outbound_clients_even_if_live_projection_fails() {
        use crate::database::Database;
        use crate::proxy::http_client;
        use crate::store::AppState;
        use std::sync::Arc;

        let _home = crate::commands::startup_tests::TestHome::new();
        struct RestoreProxy(Option<String>);
        impl Drop for RestoreProxy {
            fn drop(&mut self) {
                let _ = http_client::apply_proxy(self.0.as_deref());
            }
        }
        let _restore = RestoreProxy(http_client::get_current_proxy_url());
        let state = AppState::new(Arc::new(Database::memory().unwrap()));
        let saved = Database::memory().unwrap();
        let provider = crate::provider::Provider::with_id(
            "restored".into(),
            "Restored".into(),
            json!({"env": {"ANTHROPIC_API_KEY": "fixture"}}),
            None,
        );
        saved
            .save_provider(&crate::app_config::AppType::Claude, &provider)
            .unwrap();
        saved
            .set_current_provider(&crate::app_config::AppType::Claude, &provider.id)
            .unwrap();
        // A malformed native file must not prevent other restored state from
        // becoming effective or turn a partial restore into silent success.
        let path = crate::config::get_claude_settings_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "broken json").unwrap();
        for proxy in [Some("http://127.0.0.1:28182"), None] {
            http_client::apply_proxy(Some("http://127.0.0.1:28181")).unwrap();
            saved.set_global_proxy_url(proxy).unwrap();
            state
                .db
                .import_sql_string(&saved.export_sql_string().unwrap())
                .unwrap();
            let error = super::run_post_import_sync(&state).unwrap_err().to_string();
            assert!(error.contains("live configuration"), "{error}");
            assert_eq!(state.db.get_global_proxy_url().unwrap().as_deref(), proxy);
            assert_eq!(http_client::get_current_proxy_url().as_deref(), proxy);
        }
    }

    #[test]
    #[serial_test::serial]
    fn invalid_restored_proxy_is_reported_without_losing_the_saved_value() {
        let _home = crate::commands::startup_tests::TestHome::new();
        let state = crate::store::AppState::new(std::sync::Arc::new(
            crate::database::Database::memory().unwrap(),
        ));
        state
            .db
            .set_global_proxy_url(Some("ftp://invalid.example"))
            .unwrap();
        let error = super::run_post_import_sync(&state).unwrap_err().to_string();
        assert!(error.contains("outbound proxy"), "{error}");
        assert_eq!(
            state.db.get_global_proxy_url().unwrap().as_deref(),
            Some("ftp://invalid.example")
        );
    }

    #[test]
    fn post_sync_warning_from_result_returns_none_on_success() {
        let warning = post_sync_warning_from_result(Ok(Ok(())));
        assert!(warning.is_none());
    }

    #[test]
    fn post_sync_warning_from_result_returns_some_on_sync_error() {
        let warning =
            post_sync_warning_from_result(Ok(Err(crate::error::AppError::Config("boom".into()))));
        assert!(warning.is_some());
    }

    #[tokio::test]
    async fn post_sync_warning_from_result_returns_some_on_join_error() {
        let handle = tokio::spawn(async move {
            panic!("forced join error");
        });
        let join_err = handle.await.expect_err("task should panic");
        let warning = post_sync_warning_from_result(Err(join_err.to_string()));
        assert!(warning.is_some());
    }

    #[test]
    fn attach_warning_adds_warning_without_dropping_existing_fields() {
        let payload = json!({ "status": "downloaded" });
        let updated = attach_warning(payload, Some("post sync warning".to_string()));
        assert_eq!(
            updated.get("status").and_then(|v| v.as_str()),
            Some("downloaded")
        );
        assert_eq!(
            updated.get("warning").and_then(|v| v.as_str()),
            Some("post sync warning")
        );
    }
}
