#![allow(non_snake_case)]

use crate::config::ConfigStatus;

// File reads/writes and their existing locks belong to the blocking worker.
// Cancelling an IPC waiter must not release a write lock before I/O completes.
async fn run_plugin_task<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, crate::error::AppError> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|error| format!("Plugin configuration task failed: {error}"))?
        .map_err(|error| error.to_string())
}

/// Claude 插件：获取 ~/.claude/config.json 状态
#[tauri::command]
pub async fn get_claude_plugin_status() -> Result<ConfigStatus, String> {
    run_plugin_task(|| {
        crate::claude_plugin::claude_config_status().map(|(exists, path)| ConfigStatus {
            exists,
            path: path.to_string_lossy().to_string(),
        })
    })
    .await
}

/// Claude 插件：读取配置内容（若不存在返回 Ok(None)）
#[tauri::command]
pub async fn read_claude_plugin_config() -> Result<Option<String>, String> {
    run_plugin_task(crate::claude_plugin::read_claude_config).await
}

/// Claude 插件：写入/清除固定配置
#[tauri::command]
pub async fn apply_claude_plugin_config(official: bool) -> Result<bool, String> {
    run_plugin_task(move || {
        if official {
            crate::claude_plugin::clear_claude_config()
        } else {
            crate::claude_plugin::write_claude_config()
        }
    })
    .await
}

/// Claude 插件：检测是否已写入目标配置
#[tauri::command]
pub async fn is_claude_plugin_applied() -> Result<bool, String> {
    run_plugin_task(crate::claude_plugin::is_claude_config_applied).await
}

/// Claude Code：跳过初次安装确认（写入 ~/.claude.json 的 hasCompletedOnboarding=true）
#[tauri::command]
pub async fn apply_claude_onboarding_skip(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<bool, String> {
    let guard = state.operations.lock_for_app("claude").await;
    run_plugin_task(move || {
        let _guard = guard;
        crate::claude_mcp::set_has_completed_onboarding()
    })
    .await
}

/// Claude Code：恢复初次安装确认（删除 ~/.claude.json 的 hasCompletedOnboarding 字段）
#[tauri::command]
pub async fn clear_claude_onboarding_skip(
    state: tauri::State<'_, crate::store::AppState>,
) -> Result<bool, String> {
    let guard = state.operations.lock_for_app("claude").await;
    run_plugin_task(move || {
        let _guard = guard;
        crate::claude_mcp::clear_has_completed_onboarding()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test(flavor = "current_thread")]
    async fn cancelling_waiter_keeps_the_write_guard_until_worker_finishes() {
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let guard = lock.clone().lock_owned().await;
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let (finished, done) = tokio::sync::oneshot::channel();
        let waiter = tokio::spawn(run_plugin_task(move || {
            let guard = guard;
            entered.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(5)).unwrap();
            drop(guard);
            let _ = finished.send(());
            Ok(())
        }));
        tokio::time::timeout(Duration::from_secs(2), started)
            .await
            .unwrap()
            .unwrap();
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert!(lock.try_lock().is_err());
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), done)
            .await
            .unwrap()
            .unwrap();
        assert!(lock.try_lock().is_ok());
    }
}
