//! 故障转移切换模块
//!
//! 处理故障转移成功后的供应商切换逻辑，包括：
//! - 去重控制（避免多个请求同时触发）
//! - 前端事件发射（通过 EventSink，GUI 转发给前端；CLI 为 no-op）
//! - 托盘刷新钩子（GUI 注入；CLI 不提供）

use crate::error::AppError;
use crate::events::EventSink;
use crate::store::AppState;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Execute a core failover request using this application instance's coordinator.
pub async fn request_failover_switch(
    state: &AppState,
    sink: &dyn EventSink,
    tray_refresh: Option<Arc<dyn Fn() + Send + Sync>>,
    app_type: &str,
    provider_id: &str,
    provider_name: &str,
    route_revision: u64,
) -> Result<bool, AppError> {
    let manager = &state.failover_manager;
    let serial = manager.switch_serial();
    let _order = serial.lock().await;
    let ctx = FailoverContext {
        state,
        sink: Some(sink),
        tray_refresh,
    };
    manager
        .try_switch(
            Some(&ctx),
            app_type,
            provider_id,
            provider_name,
            route_revision,
        )
        .await
}

/// 故障转移切换时的前端上下文。CLI 只给 state（路由记录照常工作），
/// sink 与 tray_refresh 为空时对应行为跳过。
pub struct FailoverContext<'a> {
    pub state: &'a AppState,
    pub sink: Option<&'a dyn EventSink>,
    pub tray_refresh: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// 故障转移切换管理器
///
/// 负责处理故障转移成功后的供应商切换，确保 UI 能够直观反映当前使用的供应商。
#[derive(Clone)]
pub struct FailoverSwitchManager {
    /// 正在处理中的切换（key = "app_type:provider_id"）
    pending_switches: Arc<RwLock<HashSet<String>>>,
    /// 串行化故障转移 UI 切换，与 `current_providers` 更新顺序一致
    switch_serial: Arc<tokio::sync::Mutex<()>>,
}

impl Default for FailoverSwitchManager {
    fn default() -> Self {
        Self::new()
    }
}

impl FailoverSwitchManager {
    pub fn new() -> Self {
        Self {
            pending_switches: Arc::new(RwLock::new(HashSet::new())),
            switch_serial: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub(crate) fn switch_serial(&self) -> Arc<tokio::sync::Mutex<()>> {
        self.switch_serial.clone()
    }

    /// 尝试执行故障转移切换
    ///
    /// # Returns
    /// - `Ok(true)` - 切换成功执行
    /// - `Ok(false)` - 切换已在进行中，跳过
    /// - `Err(e)` - 切换过程中发生错误
    pub async fn try_switch(
        &self,
        ctx: Option<&FailoverContext<'_>>,
        app_type: &str,
        provider_id: &str,
        provider_name: &str,
        route_revision: u64,
    ) -> Result<bool, AppError> {
        let switch_key = format!("{app_type}:{provider_id}");

        // 去重检查：如果相同切换已在进行中，跳过
        {
            let mut pending = self.pending_switches.write().await;
            if pending.contains(&switch_key) {
                log::debug!("[Failover] 切换已在进行中，跳过: {app_type} -> {provider_id}");
                return Ok(false);
            }
            pending.insert(switch_key.clone());
        }

        // RAII: clear pending even if do_switch is cancelled / panics across await.
        struct PendingGuard {
            set: Arc<RwLock<HashSet<String>>>,
            key: String,
        }
        impl Drop for PendingGuard {
            fn drop(&mut self) {
                if let Ok(mut pending) = self.set.try_write() {
                    pending.remove(&self.key);
                } else {
                    let set = self.set.clone();
                    let key = self.key.clone();
                    tokio::spawn(async move {
                        set.write().await.remove(&key);
                    });
                }
            }
        }
        let _guard = PendingGuard {
            set: self.pending_switches.clone(),
            key: switch_key,
        };

        self.do_switch(ctx, app_type, provider_id, provider_name, route_revision)
            .await
    }

    async fn do_switch(
        &self,
        ctx: Option<&FailoverContext<'_>>,
        app_type: &str,
        provider_id: &str,
        provider_name: &str,
        route_revision: u64,
    ) -> Result<bool, AppError> {
        // 只有处于代理模式的应用才允许执行故障转移切换
        let Ok(app_enum) = app_type.parse::<crate::app_config::AppType>() else {
            return Ok(false);
        };
        if !crate::mode::current::is_proxy(&app_enum)? {
            log::debug!("[Failover] {app_type} 不在路由模式，跳过切换");
            return Ok(false);
        }

        log::info!("[FO-001] 切换: {app_type} → {provider_name}");

        let Some(ctx) = ctx else {
            // 没有前端上下文时无法记录路由，切换不执行（与旧逻辑中
            // app_handle 为 None 时 switched 保持 false 一致）。
            return Ok(false);
        };

        // 只换代理的路由，不写客户端文件。
        let switched = crate::mode::controller::record_failover_route(
            ctx.state,
            &app_enum,
            provider_id,
            route_revision,
        )
        .await
        .map_err(AppError::Message)?;

        if !switched {
            return Ok(false);
        }

        // GUI 注入的托盘刷新钩子；CLI 不提供则跳过。
        if let Some(refresh) = &ctx.tray_refresh {
            refresh();
        }

        // 发射事件到前端
        if let Some(sink) = ctx.sink {
            sink.emit(
                "provider-switched",
                serde_json::json!({
                    "appType": app_type,
                    "providerId": provider_id,
                    "source": "failover"  // 标识来源是故障转移
                }),
            );
        }

        Ok(switched)
    }
}
