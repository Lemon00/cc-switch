//! 供应商路由器模块
//!
//! 负责选择和管理代理目标供应商，实现智能故障转移

use crate::app_config::AppType;
use crate::database::Database;
use crate::error::AppError;
use crate::provider::Provider;
use crate::proxy::circuit_breaker::{
    AllowResult, CircuitBreaker, CircuitBreakerConfig, HalfOpenPermitGuard,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;

/// 熔断器放行结果。占用了 HalfOpen 探测名额时带着 guard，drop 即归还名额。
pub struct ProviderPermit {
    pub allowed: bool,
    pub used_half_open_permit: bool,
    pub(crate) outcome: ProviderOutcome,
    _guard: Option<HalfOpenPermitGuard>,
}

/// Captures the breaker instance and admission round for asynchronous results.
#[derive(Clone)]
pub(crate) struct ProviderOutcome {
    breaker: Arc<CircuitBreaker>,
    permit: AllowResult,
}

/// Codex Official requests carry the selected account's native Authorization
/// header. Reusing that request against another account card would cross the
/// account boundary, so these cards must never participate in provider retry.
pub fn provider_supports_failover(app_type: &AppType, provider: &Provider) -> bool {
    match app_type {
        AppType::Codex => !crate::proxy::providers::is_codex_official_provider(provider),
        AppType::Agy => crate::services::provider::agy_direct::can_route(provider),
        AppType::OpenCode => crate::mode::opencode::validate_provider(provider).is_ok(),
        _ => true,
    }
}

/// 供应商路由器
pub struct ProviderRouter {
    /// 数据库连接
    db: Arc<Database>,
    /// 熔断器管理器 - key 格式: "app_type:provider_id"
    circuit_breakers: Arc<RwLock<HashMap<String, Arc<CircuitBreaker>>>>,
    /// 每个应用、公共模型各自的轮询游标，与会话和默认路由无关。
    scheduler: Arc<std::sync::Mutex<super::routing_decision::PoolScheduler>>,
}

impl ProviderRouter {
    pub(crate) fn route_revision(&self, app: &AppType) -> u64 {
        self.db.route_revision(app)
    }

    /// 创建新的供应商路由器
    pub fn new(db: Arc<Database>) -> Self {
        Self {
            db,
            circuit_breakers: Arc::new(RwLock::new(HashMap::new())),
            scheduler: Arc::new(std::sync::Mutex::new(Default::default())),
        }
    }

    /// Successful requests keep the current pool account. Retryable upstream
    /// failures advance the next request, while the current request still tries
    /// the remaining accounts in circular order. Open circuits are skipped.
    pub async fn select_model_pool(
        &self,
        app: &AppType,
        model: &str,
        providers: Vec<Provider>,
    ) -> Result<Vec<Provider>, AppError> {
        let selection = self
            .select_model_pool_explained(app, model, providers, None)
            .await?;
        if selection.providers.is_empty() {
            return Err(AppError::AllProvidersCircuitOpen);
        }
        Ok(selection.providers)
    }

    pub async fn select_model_pool_explained(
        &self,
        app: &AppType,
        model: &str,
        providers: Vec<Provider>,
        session: Option<&str>,
    ) -> Result<super::routing_decision::Selection, AppError> {
        use super::routing_decision::{fingerprint, CandidateDecision, PoolScheduler};
        let policy =
            crate::services::routing_policy::get(&self.db, app).map_err(AppError::Message)?;
        // Includes credentials, account identity, model capabilities and policy.
        // Only the hash lives in memory; none of these values enters the trace.
        let external_credentials: Vec<_> = providers
            .iter()
            .map(|provider| {
                provider.settings_config["apiKeyEnv"]
                    .as_str()
                    .and_then(|name| std::env::var(name).ok())
            })
            .collect();
        let generation = fingerprint(&(
            &providers,
            external_credentials,
            &policy,
            self.db.route_revision(app),
            crate::services::recovery::generation(),
        ));
        let mut ready = Vec::new();
        let mut candidates = Vec::new();
        for provider in providers {
            let reason = if !provider_supports_failover(app, &provider) {
                "account_boundary"
            } else if self
                .get_or_create_circuit_breaker(app, &provider.id)
                .await
                .is_selectable()
                .await
            {
                "eligible"
            } else {
                "circuit_open"
            };
            candidates.push(CandidateDecision {
                provider_id: provider.id.clone(),
                reason: reason.into(),
            });
            if reason == "eligible" {
                ready.push(provider);
            }
        }
        Ok(PoolScheduler::select(
            &self.scheduler,
            app.as_str(),
            model,
            generation,
            &policy,
            session,
            ready,
            candidates,
        ))
    }

    /// 选择可用的供应商（支持故障转移）
    ///
    /// 返回按优先级排序的可用供应商列表：
    /// - 故障转移关闭时：仅返回当前供应商
    /// - 故障转移开启时：仅使用故障转移队列，按队列顺序依次尝试（P1 → P2 → ...）
    pub async fn select_providers(&self, app_type: &AppType) -> Result<Vec<Provider>, AppError> {
        // 代理模式下路由到代理路由那家，和直连指针无关。
        let current_provider = crate::mode::current::provider_in_use(&self.db, app_type)
            .ok()
            .flatten();
        let auto_failover_enabled = match self.db.get_proxy_config_for_app(app_type).await {
            Ok(config) => config.auto_failover_enabled,
            Err(e) => {
                log::error!("[{app_type}] 读取 proxy_config 失败: {e}，默认禁用故障转移");
                false
            }
        };
        self.select_providers_with_current(app_type, current_provider, auto_failover_enabled)
            .await
    }

    /// 同 [`Self::select_providers`]，正在用的那家由调用方给出：处理请求时上下文已经读过
    /// 一次（要读 `live-state.json` 和这一行），不用每个请求再读一遍，两处用的也一定是
    /// 同一家。故障转移开关也沿用本次请求已读取的配置。
    pub async fn select_providers_with_current(
        &self,
        app_type: &AppType,
        current_provider: Option<Provider>,
        auto_failover_enabled: bool,
    ) -> Result<Vec<Provider>, AppError> {
        let mut result = Vec::new();
        let mut total_providers = 0usize;
        let mut circuit_open_count = 0usize;
        let agy_route = if auto_failover_enabled && *app_type == AppType::Agy {
            let current = current_provider
                .as_ref()
                .ok_or(AppError::NoProvidersConfigured)?;
            if !provider_supports_failover(app_type, current) {
                return Err(AppError::NoProvidersConfigured);
            }
            Some(crate::services::provider::agy_direct::projection(current)?)
        } else {
            None
        };

        if *app_type == AppType::OpenCode
            && current_provider
                .as_ref()
                .is_some_and(|p| !provider_supports_failover(app_type, p))
        {
            return Err(AppError::NoProvidersConfigured);
        }
        if auto_failover_enabled
            && current_provider
                .as_ref()
                .is_some_and(|provider| !provider_supports_failover(app_type, provider))
        {
            // A selected Codex Official account is an explicit account choice.
            // Keep it as a single route even if an old failover setting remains
            // enabled; retrying would reuse its inbound token for another card.
            total_providers = 1;
            result.push(current_provider.expect("checked above"));
        } else if auto_failover_enabled {
            // 故障转移开启：仅按队列顺序依次尝试（P1 → P2 → ...）
            // 使用 DAO 返回的排序结果，确保和前端展示一致
            for provider in self.db.get_failover_providers(app_type)? {
                if !provider_supports_failover(app_type, &provider) {
                    continue;
                }
                if let Some(route) = &agy_route {
                    let candidate = crate::services::provider::agy_direct::projection(&provider)?;
                    if candidate.wire_protocol() != route.wire_protocol() {
                        continue;
                    }
                }
                total_providers += 1;

                let breaker = self
                    .get_or_create_circuit_breaker(app_type, &provider.id)
                    .await;

                if breaker.is_selectable().await {
                    result.push(provider);
                } else {
                    circuit_open_count += 1;
                }
            }
        } else {
            // 故障转移关闭：仅使用当前供应商，跳过熔断器检查
            if let Some(current) = current_provider {
                total_providers = 1;
                result.push(current);
            }
        }

        if result.is_empty() {
            if total_providers > 0 && circuit_open_count == total_providers {
                log::warn!("[{app_type}] [FO-004] 所有供应商均已熔断");
                return Err(AppError::AllProvidersCircuitOpen);
            } else {
                log::warn!("[{app_type}] [FO-005] 未配置供应商");
                return Err(AppError::NoProvidersConfigured);
            }
        }

        Ok(result)
    }

    /// 请求执行前获取熔断器“放行许可”
    ///
    /// - Closed：直接放行
    /// - Open：超时到达后切到 HalfOpen 并放行一次探测
    /// - HalfOpen：按限流规则放行探测
    ///
    /// 占用了 HalfOpen 探测名额时，名额由返回值里的 guard 持有：这次尝试结束（或请求
    /// 中途被丢弃）guard 一 drop 就归还，调用方要让它活到尝试结束。
    pub async fn allow_provider_request(
        &self,
        provider_id: &str,
        app_type: &AppType,
        bypass: bool,
    ) -> ProviderPermit {
        let breaker = self
            .get_or_create_circuit_breaker(app_type, provider_id)
            .await;
        let result = breaker.allow_request(bypass).await;
        // 拿到名额和交给 guard 之间不能有 await，否则在这里被取消同样会漏还。
        let guard = result
            .used_half_open_permit
            .then(|| HalfOpenPermitGuard::new(breaker.clone(), result.half_open_round));
        ProviderPermit {
            allowed: result.allowed,
            used_half_open_permit: result.used_half_open_permit,
            outcome: ProviderOutcome {
                breaker,
                permit: result,
            },
            _guard: guard,
        }
    }

    /// 记录供应商请求结果
    pub(crate) async fn record_result(
        &self,
        provider_id: &str,
        app_type: &AppType,
        outcome: &ProviderOutcome,
        success: bool,
        error_msg: Option<String>,
    ) -> Result<(), AppError> {
        // 1. 按应用独立获取熔断器配置
        let failure_threshold = match self.db.get_proxy_config_for_app(app_type).await {
            Ok(app_config) => app_config.circuit_failure_threshold,
            Err(_) => 5, // 默认值
        };

        // A forgotten breaker belongs to an old provider/reset state. Do not
        // recreate it merely because a request that was already in flight ended.
        let key = format!("{}:{provider_id}", app_type.as_str());
        let current = self.circuit_breakers.read().await.get(&key).cloned();
        if !current.is_some_and(|breaker| Arc::ptr_eq(&breaker, &outcome.breaker)) {
            return Ok(());
        }
        let accepted = if success {
            outcome.breaker.record_success(&outcome.permit).await
        } else {
            outcome.breaker.record_failure(&outcome.permit).await
        };
        if !accepted {
            return Ok(());
        }

        // 3. 更新数据库健康状态（使用配置的阈值）
        self.db
            .update_provider_health_with_threshold(
                provider_id,
                app_type,
                success,
                error_msg,
                failure_threshold,
            )
            .await?;

        Ok(())
    }

    /// 重置熔断器（手动恢复）
    pub async fn reset_circuit_breaker(&self, circuit_key: &str) {
        let breakers = self.circuit_breakers.read().await;
        if let Some(breaker) = breakers.get(circuit_key) {
            breaker.reset().await;
        }
    }

    /// 重置指定供应商的熔断器
    pub async fn reset_provider_breaker(&self, provider_id: &str, app_type: &str) {
        let circuit_key = format!("{app_type}:{provider_id}");
        self.reset_circuit_breaker(&circuit_key).await;
    }

    /// 丢掉熔断器状态（`provider_id` 为 `None` 时丢掉这个应用的全部）。DB 里的健康状态被清掉
    /// 时调用：不丢的话卡片显示健康，路由却还在跳过它，直到熔断超时。
    pub async fn forget(&self, app_type: &str, provider_id: Option<&str>) {
        let mut breakers = self.circuit_breakers.write().await;
        match provider_id {
            Some(provider_id) => {
                breakers.remove(&format!("{app_type}:{provider_id}"));
            }
            None => {
                let prefix = format!("{app_type}:");
                breakers.retain(|key, _| !key.starts_with(&prefix));
            }
        }
    }

    /// 更新所有熔断器的配置（热更新）
    pub async fn update_all_configs(&self, config: CircuitBreakerConfig) {
        let breakers = self.circuit_breakers.read().await;
        for breaker in breakers.values() {
            breaker.update_config(config.clone()).await;
        }
    }

    /// 更新指定应用已创建熔断器的配置（热更新）
    pub async fn update_app_configs(&self, app_type: &AppType, config: CircuitBreakerConfig) {
        let prefix = format!("{app_type}:");
        let breakers = self.circuit_breakers.read().await;
        for (key, breaker) in breakers.iter() {
            if key.starts_with(&prefix) {
                breaker.update_config(config.clone()).await;
            }
        }
    }

    /// 获取熔断器状态
    #[allow(dead_code)]
    pub async fn get_circuit_breaker_stats(
        &self,
        provider_id: &str,
        app_type: &AppType,
    ) -> Option<crate::proxy::circuit_breaker::CircuitBreakerStats> {
        let circuit_key = format!("{app_type}:{provider_id}");
        let breakers = self.circuit_breakers.read().await;

        if let Some(breaker) = breakers.get(&circuit_key) {
            Some(breaker.get_stats().await)
        } else {
            None
        }
    }

    /// 获取或创建熔断器
    async fn get_or_create_circuit_breaker(
        &self,
        app_type: &AppType,
        provider_id: &str,
    ) -> Arc<CircuitBreaker> {
        let key = format!("{app_type}:{provider_id}");
        // 先尝试读锁获取
        {
            let breakers = self.circuit_breakers.read().await;
            if let Some(breaker) = breakers.get(&key) {
                return breaker.clone();
            }
        }

        // 如果不存在，获取写锁创建
        let mut breakers = self.circuit_breakers.write().await;

        // 双重检查，防止竞争条件
        if let Some(breaker) = breakers.get(&key) {
            return breaker.clone();
        }

        // 按应用独立读取熔断器配置
        let config = match self.db.get_proxy_config_for_app(app_type).await {
            Ok(app_config) => crate::proxy::circuit_breaker::CircuitBreakerConfig {
                failure_threshold: app_config.circuit_failure_threshold,
                success_threshold: app_config.circuit_success_threshold,
                timeout_seconds: app_config.circuit_timeout_seconds as u64,
                error_rate_threshold: app_config.circuit_error_rate_threshold,
                min_requests: app_config.circuit_min_requests,
            },
            Err(_) => crate::proxy::circuit_breaker::CircuitBreakerConfig::default(),
        };

        let breaker = Arc::new(CircuitBreaker::new(config).with_label(key.as_str()));
        breakers.insert(key, breaker.clone());

        breaker
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::Database;
    use crate::provider::{AuthBinding, AuthBindingSource, ProviderMeta};
    use serde_json::json;
    use serial_test::serial;
    use std::env;
    use tempfile::TempDir;

    async fn outcome_router() -> ProviderRouter {
        let db = Arc::new(Database::memory().unwrap());
        let provider = Provider::with_id("p".into(), "Provider".into(), json!({}), None);
        db.save_provider(&AppType::Claude, &provider).unwrap();
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        config.circuit_failure_threshold = 1;
        config.circuit_success_threshold = 1;
        config.circuit_timeout_seconds = 0;
        db.update_proxy_config_for_app(config).await.unwrap();
        ProviderRouter::new(db)
    }

    async fn fail_request(router: &ProviderRouter) {
        let request = router
            .allow_provider_request("p", &AppType::Claude, false)
            .await;
        assert!(request.allowed);
        router
            .record_result("p", &AppType::Claude, &request.outcome, false, None)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn late_closed_result_does_not_complete_a_half_open_probe() {
        use crate::proxy::circuit_breaker::CircuitState;
        for success in [true, false] {
            let router = outcome_router().await;
            let slow = router
                .allow_provider_request("p", &AppType::Claude, false)
                .await;
            assert!(!slow.used_half_open_permit);
            fail_request(&router).await;
            let probe = router
                .allow_provider_request("p", &AppType::Claude, false)
                .await;
            assert!(probe.used_half_open_permit);
            // The old ordinary request ends while the recovery probe is still running.
            router
                .record_result("p", &AppType::Claude, &slow.outcome, success, None)
                .await
                .unwrap();
            let stats = router
                .get_circuit_breaker_stats("p", &AppType::Claude)
                .await
                .unwrap();
            assert_eq!(stats.state, CircuitState::HalfOpen);
            assert!(
                !router
                    .allow_provider_request("p", &AppType::Claude, false)
                    .await
                    .allowed
            );
            router
                .record_result("p", &AppType::Claude, &probe.outcome, true, None)
                .await
                .unwrap();
            assert_eq!(
                router
                    .get_circuit_breaker_stats("p", &AppType::Claude)
                    .await
                    .unwrap()
                    .state,
                CircuitState::Closed
            );
        }
    }

    #[tokio::test]
    async fn old_probe_outcomes_cannot_change_a_new_round() {
        use crate::proxy::circuit_breaker::CircuitState;
        for success in [true, false] {
            let router = outcome_router().await;
            fail_request(&router).await;
            let old = router
                .allow_provider_request("p", &AppType::Claude, false)
                .await;
            router.reset_provider_breaker("p", "claude").await;
            fail_request(&router).await;
            let current = router
                .allow_provider_request("p", &AppType::Claude, false)
                .await;
            assert!(current.used_half_open_permit);
            router
                .record_result("p", &AppType::Claude, &old.outcome, success, None)
                .await
                .unwrap();
            assert_eq!(
                router
                    .get_circuit_breaker_stats("p", &AppType::Claude)
                    .await
                    .unwrap()
                    .state,
                CircuitState::HalfOpen
            );
            drop(old);
            assert!(
                !router
                    .allow_provider_request("p", &AppType::Claude, false)
                    .await
                    .allowed
            );
            router
                .record_result("p", &AppType::Claude, &current.outcome, true, None)
                .await
                .unwrap();
            assert_eq!(
                router
                    .get_circuit_breaker_stats("p", &AppType::Claude)
                    .await
                    .unwrap()
                    .state,
                CircuitState::Closed
            );
        }
    }

    #[tokio::test]
    async fn manual_reset_invalidates_inflight_closed_outcomes() {
        let router = outcome_router().await;
        let old = router
            .allow_provider_request("p", &AppType::Claude, false)
            .await;
        router.reset_provider_breaker("p", "claude").await;
        router
            .record_result("p", &AppType::Claude, &old.outcome, false, None)
            .await
            .unwrap();
        let stats = router
            .get_circuit_breaker_stats("p", &AppType::Claude)
            .await
            .unwrap();
        assert_eq!(
            stats.state,
            crate::proxy::circuit_breaker::CircuitState::Closed
        );
        assert_eq!(stats.total_requests, 0);
    }

    #[tokio::test]
    async fn forgotten_breakers_are_not_recreated_by_inflight_outcomes() {
        let router = outcome_router().await;
        let old = router
            .allow_provider_request("p", &AppType::Claude, false)
            .await;
        router.forget("claude", Some("p")).await;
        router
            .record_result("p", &AppType::Claude, &old.outcome, false, None)
            .await
            .unwrap();
        assert!(router
            .get_circuit_breaker_stats("p", &AppType::Claude)
            .await
            .is_none());
    }

    fn managed_codex_official(id: &str, account_id: &str) -> Provider {
        let mut provider = Provider::with_id(
            id.to_string(),
            "OpenAI Official".to_string(),
            json!({ "auth": {}, "config": "" }),
            None,
        );
        provider.category = Some("official".to_string());
        provider.meta = Some(ProviderMeta {
            provider_type: Some("codex_oauth".to_string()),
            auth_binding: Some(AuthBinding {
                source: AuthBindingSource::ManagedAccount,
                auth_provider: Some("codex_oauth".to_string()),
                account_id: Some(account_id.to_string()),
            }),
            ..Default::default()
        });
        provider
    }

    struct TempHome {
        #[allow(dead_code)]
        dir: TempDir,
        original_home: Option<String>,
        original_userprofile: Option<String>,
        original_test_home: Option<String>,
    }

    impl TempHome {
        fn new() -> Self {
            let dir = TempDir::new().expect("failed to create temp home");
            let original_home = env::var("HOME").ok();
            let original_userprofile = env::var("USERPROFILE").ok();
            let original_test_home = env::var("CC_SWITCH_TEST_HOME").ok();

            env::set_var("HOME", dir.path());
            env::set_var("USERPROFILE", dir.path());
            env::set_var("CC_SWITCH_TEST_HOME", dir.path());
            crate::settings::update_settings(Default::default())
                .expect("initialize settings for isolated test home");

            Self {
                dir,
                original_home,
                original_userprofile,
                original_test_home,
            }
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            match &self.original_home {
                Some(value) => env::set_var("HOME", value),
                None => env::remove_var("HOME"),
            }

            match &self.original_userprofile {
                Some(value) => env::set_var("USERPROFILE", value),
                None => env::remove_var("USERPROFILE"),
            }

            match &self.original_test_home {
                Some(value) => env::set_var("CC_SWITCH_TEST_HOME", value),
                None => env::remove_var("CC_SWITCH_TEST_HOME"),
            }
        }
    }

    #[tokio::test]
    #[serial]
    async fn test_provider_router_creation() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let router = ProviderRouter::new(db);

        let breaker = router
            .get_or_create_circuit_breaker(&AppType::Claude, "test")
            .await;
        assert!(breaker.allow_request(false).await.allowed);
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_disabled_uses_current_provider() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);

        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.save_provider(&AppType::Claude, &provider_b).unwrap();
        db.set_current_provider(&AppType::Claude, "a").unwrap();
        db.add_to_failover_queue(&AppType::Claude, "b").unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers(&AppType::Claude).await.unwrap();

        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_enabled_uses_queue_order_ignoring_current() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        // 设置 sort_index 来控制顺序：b=1, a=2
        let mut provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        provider_a.sort_index = Some(2);
        let mut provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        provider_b.sort_index = Some(1);

        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.save_provider(&AppType::Claude, &provider_b).unwrap();
        db.set_current_provider(&AppType::Claude, "a").unwrap();

        db.add_to_failover_queue(&AppType::Claude, "b").unwrap();
        db.add_to_failover_queue(&AppType::Claude, "a").unwrap();

        // 启用自动故障转移（使用新的 proxy_config API）
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers(&AppType::Claude).await.unwrap();

        assert_eq!(providers.len(), 2);
        // 故障转移开启时：仅按队列顺序选择（忽略当前供应商）
        assert_eq!(providers[0].id, "b");
        assert_eq!(providers[1].id, "a");
    }

    #[tokio::test]
    #[serial]
    async fn agy_failover_obeys_the_current_gateway_protocol() {
        let db = Arc::new(Database::memory().unwrap());
        let router = ProviderRouter::new(db.clone());
        let gateway = |id: &str, protocol: &str| {
            Provider::with_id(
                id.into(),
                id.into(),
                json!({
                    "env": {"GEMINI_API_KEY": "test", "GOOGLE_GEMINI_BASE_URL": "https://example.org"},
                    "gateway": {"wireProtocol": protocol}
                }),
                None,
            )
        };
        for protocol in ["genai", "openai"] {
            db.save_provider(&AppType::Agy, &gateway(protocol, protocol))
                .unwrap();
            db.add_to_failover_queue(&AppType::Agy, protocol).unwrap();
            let current = Some(gateway("route", "openai"));
            let selected = router
                .select_providers_with_current(&AppType::Agy, current, true)
                .await;
            if protocol == "genai" {
                assert!(matches!(selected, Err(AppError::NoProvidersConfigured)));
            } else {
                let providers = selected.unwrap();
                assert_eq!(providers.len(), 1);
                assert_eq!(providers[0].id, "openai");
            }
        }
        let providers = router
            .select_providers_with_current(&AppType::Agy, Some(gateway("route", "genai")), true)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "genai");
    }

    #[tokio::test]
    #[serial]
    async fn test_failover_enabled_uses_queue_only_even_if_current_not_in_queue() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let mut provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);
        provider_b.sort_index = Some(1);

        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.save_provider(&AppType::Claude, &provider_b).unwrap();
        db.set_current_provider(&AppType::Claude, "a").unwrap();

        // 只把 b 加入故障转移队列（模拟“当前供应商不在队列里”的常见配置）
        db.add_to_failover_queue(&AppType::Claude, "b").unwrap();

        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());
        let providers = router.select_providers(&AppType::Claude).await.unwrap();

        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "b");
    }

    #[tokio::test]
    #[serial]
    async fn codex_official_current_stays_single_route_when_failover_is_stale() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let official = managed_codex_official("official-a", "account-a");
        let fallback = Provider::with_id(
            "fallback".to_string(),
            "Fallback".to_string(),
            json!({}),
            None,
        );
        db.save_provider(&AppType::Codex, &official).unwrap();
        db.save_provider(&AppType::Codex, &fallback).unwrap();
        db.set_current_provider(&AppType::Codex, &official.id)
            .unwrap();
        db.add_to_failover_queue(&AppType::Codex, &fallback.id)
            .unwrap();

        let mut config = db.get_proxy_config_for_app(&AppType::Codex).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let providers = ProviderRouter::new(db)
            .select_providers(&AppType::Codex)
            .await
            .unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, official.id);
    }

    #[tokio::test]
    #[serial]
    async fn stale_codex_official_queue_entries_are_not_retry_targets() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        let current = Provider::with_id(
            "third-party".to_string(),
            "Third Party".to_string(),
            json!({}),
            None,
        );
        let official = managed_codex_official("official-a", "account-a");
        let fallback = Provider::with_id(
            "fallback".to_string(),
            "Fallback".to_string(),
            json!({}),
            None,
        );
        db.save_provider(&AppType::Codex, &current).unwrap();
        db.save_provider(&AppType::Codex, &official).unwrap();
        db.save_provider(&AppType::Codex, &fallback).unwrap();
        db.set_current_provider(&AppType::Codex, &current.id)
            .unwrap();
        db.add_to_failover_queue(&AppType::Codex, &official.id)
            .unwrap();
        db.add_to_failover_queue(&AppType::Codex, &fallback.id)
            .unwrap();

        let mut config = db.get_proxy_config_for_app(&AppType::Codex).await.unwrap();
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let providers = ProviderRouter::new(db)
            .select_providers(&AppType::Codex)
            .await
            .unwrap();
        assert_eq!(
            providers
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            vec!["fallback"]
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_select_providers_does_not_consume_half_open_permit() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        let provider_b =
            Provider::with_id("b".to_string(), "Provider B".to_string(), json!({}), None);

        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.save_provider(&AppType::Claude, &provider_b).unwrap();

        db.add_to_failover_queue(&AppType::Claude, "a").unwrap();
        db.add_to_failover_queue(&AppType::Claude, "b").unwrap();

        // 启用自动故障转移（使用新的 proxy_config API）
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        // 1 次失败即熔断，0 秒超时立即进入 HalfOpen
        config.circuit_failure_threshold = 1;
        config.circuit_success_threshold = 2;
        config.circuit_timeout_seconds = 0;
        config.circuit_error_rate_threshold = 0.6;
        config.circuit_min_requests = 10;
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());

        router
            .record_result(
                "b",
                &AppType::Claude,
                &router
                    .allow_provider_request("b", &AppType::Claude, false)
                    .await
                    .outcome,
                false,
                Some("fail".to_string()),
            )
            .await
            .unwrap();

        let providers = router.select_providers(&AppType::Claude).await.unwrap();
        assert_eq!(providers.len(), 2);

        assert!(
            router
                .allow_provider_request("b", &AppType::Claude, false)
                .await
                .allowed
        );
    }

    #[tokio::test]
    #[serial]
    async fn test_dropping_permit_frees_half_open_slot() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());

        // 配置熔断器：1 次失败即熔断，0 秒超时立即进入 HalfOpen
        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();

        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.add_to_failover_queue(&AppType::Claude, "a").unwrap();

        // 启用自动故障转移
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        // 1 次失败即熔断，0 秒超时立即进入 HalfOpen
        config.circuit_failure_threshold = 1;
        config.circuit_success_threshold = 2;
        config.circuit_timeout_seconds = 0;
        config.circuit_error_rate_threshold = 0.6;
        config.circuit_min_requests = 10;
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());

        // 触发熔断：1 次失败
        router
            .record_result(
                "a",
                &AppType::Claude,
                &router
                    .allow_provider_request("a", &AppType::Claude, false)
                    .await
                    .outcome,
                false,
                Some("fail".to_string()),
            )
            .await
            .unwrap();

        // 第一次请求：获取 HalfOpen 探测名额
        let first = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(first.allowed);
        assert!(first.used_half_open_permit);

        // 第二次请求应被拒绝（名额已被占用）
        let second = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(!second.allowed);

        // 第一次请求结束（或被中途丢弃）：放行结果一 drop 就归还名额
        drop(first);

        // 第三次请求应被允许（名额已释放）
        let third = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(third.allowed);
        assert!(third.used_half_open_permit);
    }

    /// 拿着探测名额的请求被中途丢弃（客户端断开取消了 future）也要归还名额，
    /// 否则这家一直停在 HalfOpen、所有请求都被拒绝，直到重启（#7206 / #9292）。
    #[tokio::test]
    #[serial]
    async fn test_cancelled_probe_returns_half_open_slot() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();
        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.add_to_failover_queue(&AppType::Claude, "a").unwrap();
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        // 1 次失败即熔断，0 秒超时立即进入 HalfOpen
        config.circuit_failure_threshold = 1;
        config.circuit_success_threshold = 2;
        config.circuit_timeout_seconds = 0;
        config.circuit_error_rate_threshold = 0.6;
        config.circuit_min_requests = 10;
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = Arc::new(ProviderRouter::new(db.clone()));
        router
            .record_result(
                "a",
                &AppType::Claude,
                &router
                    .allow_provider_request("a", &AppType::Claude, false)
                    .await
                    .outcome,
                false,
                Some("fail".to_string()),
            )
            .await
            .unwrap();

        // 探测请求拿到名额后卡在上游，然后整个任务被取消，结果一直没记。
        let (acquired_tx, acquired_rx) = tokio::sync::oneshot::channel();
        let probe_router = router.clone();
        let probe = tokio::spawn(async move {
            let permit = probe_router
                .allow_provider_request("a", &AppType::Claude, false)
                .await;
            let _ = acquired_tx.send((permit.allowed, permit.used_half_open_permit));
            std::future::pending::<()>().await;
            drop(permit);
        });
        assert_eq!(acquired_rx.await.unwrap(), (true, true));
        assert!(
            !router
                .allow_provider_request("a", &AppType::Claude, false)
                .await
                .allowed
        );

        probe.abort();
        let _ = probe.await;

        let next = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(next.allowed);
        assert!(next.used_half_open_permit);
    }

    /// 上一轮探测的放行结果晚到 drop，不能把新一轮正在进行的探测名额还掉，
    /// 否则同一轮会同时放出两个探测请求。
    #[tokio::test]
    #[serial]
    async fn test_stale_probe_permit_does_not_free_next_round_slot() {
        let _home = TempHome::new();
        let db = Arc::new(Database::memory().unwrap());
        db.update_circuit_breaker_config(&CircuitBreakerConfig {
            failure_threshold: 1,
            timeout_seconds: 0,
            ..Default::default()
        })
        .await
        .unwrap();
        let provider_a =
            Provider::with_id("a".to_string(), "Provider A".to_string(), json!({}), None);
        db.save_provider(&AppType::Claude, &provider_a).unwrap();
        db.add_to_failover_queue(&AppType::Claude, "a").unwrap();
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        // 1 次失败即熔断，0 秒超时立即进入 HalfOpen
        config.circuit_failure_threshold = 1;
        config.circuit_success_threshold = 2;
        config.circuit_timeout_seconds = 0;
        config.circuit_error_rate_threshold = 0.6;
        config.circuit_min_requests = 10;
        config.auto_failover_enabled = true;
        db.update_proxy_config_for_app(config).await.unwrap();

        let router = ProviderRouter::new(db.clone());
        router
            .record_result(
                "a",
                &AppType::Claude,
                &router
                    .allow_provider_request("a", &AppType::Claude, false)
                    .await
                    .outcome,
                false,
                Some("fail".to_string()),
            )
            .await
            .unwrap();

        // A 拿到第一轮的名额，探测失败 → Open（A 的放行结果还没 drop）
        let a = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(a.used_half_open_permit);
        router
            .record_result(
                "a",
                &AppType::Claude,
                &a.outcome,
                false,
                Some("fail".to_string()),
            )
            .await
            .unwrap();

        // 超时为 0：B 立刻进入第二轮并拿到名额
        let b = router
            .allow_provider_request("a", &AppType::Claude, false)
            .await;
        assert!(b.allowed);
        assert!(b.used_half_open_permit);

        // A 这时才 drop：只能作废自己那一轮的名额，B 的还占着
        drop(a);
        assert!(
            !router
                .allow_provider_request("a", &AppType::Claude, false)
                .await
                .allowed
        );

        drop(b);
        assert!(
            router
                .allow_provider_request("a", &AppType::Claude, false)
                .await
                .allowed
        );
    }
    #[tokio::test]
    async fn model_pools_stay_on_the_current_account_until_failure_and_skip_open_circuits() {
        let db = Arc::new(Database::memory().unwrap());
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        config.circuit_failure_threshold = 1;
        config.circuit_timeout_seconds = 60;
        db.update_proxy_config_for_app(config).await.unwrap();
        let pool: Vec<_> = ["a", "b", "c"]
            .into_iter()
            .map(|id| Provider::with_id(id.into(), id.into(), json!({}), None))
            .collect();
        for p in &pool {
            db.save_provider(&AppType::Claude, p).unwrap();
        }
        let router = ProviderRouter::new(db);
        for _ in 0..4 {
            let picked = router
                .select_model_pool(&AppType::Claude, "group/shared", pool.clone())
                .await
                .unwrap();
            assert_eq!(
                picked.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
                ["a", "b", "c"]
            );
        }
        assert_eq!(
            router
                .select_model_pool(&AppType::Claude, "group/other", pool.clone())
                .await
                .unwrap()[0]
                .id,
            "a"
        );
        let selection = router
            .select_model_pool_explained(&AppType::Claude, "group/shared", pool.clone(), None)
            .await
            .unwrap();
        selection.progress.unwrap().retryable_failure("a");
        router
            .record_result(
                "b",
                &AppType::Claude,
                &router
                    .allow_provider_request("b", &AppType::Claude, false)
                    .await
                    .outcome,
                false,
                Some("failed".into()),
            )
            .await
            .unwrap();
        let picked = router
            .select_model_pool(&AppType::Claude, "group/shared", pool.clone())
            .await
            .unwrap();
        assert_eq!(
            picked.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["a", "c"]
        );
        for id in ["a", "c"] {
            router
                .record_result(
                    id,
                    &AppType::Claude,
                    &router
                        .allow_provider_request(id, &AppType::Claude, false)
                        .await
                        .outcome,
                    false,
                    Some("failed".into()),
                )
                .await
                .unwrap();
        }
        assert!(matches!(
            router
                .select_model_pool(&AppType::Claude, "group/shared", pool)
                .await,
            Err(AppError::AllProvidersCircuitOpen)
        ));
    }

    #[tokio::test]
    async fn concurrent_successful_model_requests_keep_the_same_account() {
        let db = Arc::new(Database::memory().unwrap());
        let router = Arc::new(ProviderRouter::new(db));
        let mut tasks = Vec::new();
        for _ in 0..60 {
            let router = router.clone();
            tasks.push(tokio::spawn(async move {
                let pool = ["a", "b", "c"]
                    .into_iter()
                    .map(|id| Provider::with_id(id.into(), id.into(), json!({}), None))
                    .collect();
                router
                    .select_model_pool(&AppType::Claude, "group/shared", pool)
                    .await
                    .unwrap()[0]
                    .id
                    .clone()
            }));
        }
        let mut counts = HashMap::new();
        for task in tasks {
            *counts.entry(task.await.unwrap()).or_insert(0) += 1;
        }
        assert_eq!(counts["a"], 60);
    }

    #[tokio::test]
    async fn persisted_priority_and_affinity_follow_config_and_restore_generations() {
        use crate::services::routing_policy::{self, RoutingPolicy, Strategy};
        let db = Arc::new(Database::memory().unwrap());
        let mut pool: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|id| {
                Provider::with_id(
                    id.into(),
                    id.into(),
                    json!({"env":{"ANTHROPIC_AUTH_TOKEN":"old-key"}}),
                    None,
                )
            })
            .collect();
        for p in &pool {
            db.save_provider(&AppType::Claude, p).unwrap();
        }
        routing_policy::save(
            &db,
            &AppType::Claude,
            &RoutingPolicy {
                strategy: Strategy::Priority,
                session_affinity: true,
                priority: vec!["b".into()],
                ..Default::default()
            },
        )
        .unwrap();
        let router = Arc::new(ProviderRouter::new(db.clone()));
        let mut tasks = vec![];
        for _ in 0..20 {
            let router = router.clone();
            let pool = pool.clone();
            tasks.push(tokio::spawn(async move {
                router
                    .select_model_pool_explained(&AppType::Claude, "group/m", pool, Some("session"))
                    .await
                    .unwrap()
            }));
        }
        for task in tasks {
            assert_eq!(task.await.unwrap().providers[0].id, "b");
        }
        pool[1].settings_config["env"]["ANTHROPIC_AUTH_TOKEN"] = json!("new-key");
        let changed = router
            .select_model_pool_explained(&AppType::Claude, "group/m", pool.clone(), Some("session"))
            .await
            .unwrap();
        assert_eq!(changed.decision.affinity, "invalidated");
        db.invalidate_state_after_replacement();
        let restored = router
            .select_model_pool_explained(&AppType::Claude, "group/m", pool, Some("session"))
            .await
            .unwrap();
        assert_eq!(restored.decision.affinity, "invalidated");
        assert!(!serde_json::to_string(&restored.decision)
            .unwrap()
            .contains("new-key"));
    }
}
