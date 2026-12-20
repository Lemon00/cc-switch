//! 代理功能数据访问层
//!
//! 处理代理配置、Provider健康状态和使用统计的数据库操作

use crate::app_config::AppType;
use crate::error::AppError;
use crate::proxy_config::*;
use std::str::FromStr;

use rusqlite::OptionalExtension;

use super::super::{lock_conn, lock_recovering, Database};

pub const PRICING_SOURCE_RESPONSE: &str = "response";
pub const PRICING_SOURCE_REQUEST: &str = "request";

fn proxy_config_read_app(app_type: &AppType) -> Option<AppType> {
    match app_type {
        app if app.supports_local_proxy() => Some(app.clone()),
        _ => None,
    }
}

fn proxy_config_write_app(app_type: &AppType) -> Option<AppType> {
    match app_type {
        app if app.supports_local_proxy() => Some(app.clone()),

        _ => None,
    }
}

fn default_app_proxy_config(app_type: &AppType) -> AppProxyConfig {
    AppProxyConfig {
        app_type: app_type.to_string(),
        enabled: false,
        auto_failover_enabled: false,
        max_retries: 3,
        streaming_first_byte_timeout: 60,
        streaming_idle_timeout: 120,
        non_streaming_timeout: 600,
        circuit_failure_threshold: 4,
        circuit_success_threshold: 2,
        circuit_timeout_seconds: 60,
        circuit_error_rate_threshold: 0.6,
        circuit_min_requests: 10,
    }
}

fn validate_pricing_source(value: &str) -> Result<&str, AppError> {
    let trimmed = value.trim();
    if trimmed == PRICING_SOURCE_RESPONSE || trimmed == PRICING_SOURCE_REQUEST {
        Ok(trimmed)
    } else {
        Err(AppError::localized(
            "error.invalidPricingMode",
            format!("无效计费模式: {value}"),
            format!("Invalid pricing mode: {value}"),
        ))
    }
}

impl Database {
    // ==================== Global Proxy Config ====================

    /// 获取全局代理配置（统一字段）
    ///
    /// 从 claude 行读取（三行镜像一致）
    pub fn read_global_proxy_config(&self) -> Result<Option<GlobalProxyConfig>, AppError> {
        use rusqlite::OptionalExtension;
        let conn = lock_conn!(self.conn);
        conn.query_row(
            "SELECT proxy_enabled, listen_address, listen_port, enable_logging
                 FROM proxy_config WHERE app_type = 'claude'",
            [],
            |row| {
                Ok(GlobalProxyConfig {
                    proxy_enabled: row.get::<_, i32>(0)? != 0,
                    listen_address: row.get(1)?,
                    listen_port: row.get::<_, i64>(2)?.clamp(0, i64::from(u16::MAX)) as u16,
                    enable_logging: row.get::<_, i32>(3)? != 0,
                })
            },
        )
        .optional()
        .map_err(|e| AppError::Database(e.to_string()))
    }

    pub async fn get_global_proxy_config(&self) -> Result<GlobalProxyConfig, AppError> {
        match self.read_global_proxy_config()? {
            Some(config) => Ok(config),
            None => {
                // 如果不存在，创建默认配置
                self.init_proxy_config_rows().await?;
                Ok(GlobalProxyConfig {
                    proxy_enabled: false,
                    listen_address: "127.0.0.1".to_string(),
                    listen_port: 15721,
                    enable_logging: true,
                })
            }
        }
    }

    /// 更新全局代理配置（镜像写三行）
    pub async fn update_global_proxy_config(
        &self,
        config: GlobalProxyConfig,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE proxy_config SET
                proxy_enabled = ?1,
                listen_address = ?2,
                listen_port = ?3,
                enable_logging = ?4,
                updated_at = datetime('now')",
            rusqlite::params![
                if config.proxy_enabled { 1 } else { 0 },
                config.listen_address,
                config.listen_port as i32,
                if config.enable_logging { 1 } else { 0 },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 获取计费模式来源（同步只读；未找到行时返回默认值，不触发整表 seed）
    pub fn get_pricing_model_source_sync(&self, app_type: &AppType) -> Result<String, AppError> {
        let conn = lock_conn!(self.conn);
        match conn
            .query_row(
                "SELECT pricing_model_source FROM proxy_config WHERE app_type = ?1",
                [app_type],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| AppError::Database(e.to_string()))?
        {
            Some(value) => Ok(value),
            None => Ok(PRICING_SOURCE_RESPONSE.to_string()),
        }
    }

    /// 获取计费模式来源
    pub async fn get_pricing_model_source(&self, app_type: &AppType) -> Result<String, AppError> {
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT pricing_model_source FROM proxy_config WHERE app_type = ?1",
                [app_type],
                |row| row.get(0),
            )
        };

        match result {
            Ok(value) => Ok(value),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                self.init_proxy_config_rows().await?;
                Ok(PRICING_SOURCE_RESPONSE.to_string())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 设置计费模式来源
    pub async fn set_pricing_model_source(
        &self,
        app_type: &AppType,
        value: &str,
    ) -> Result<(), AppError> {
        let trimmed = validate_pricing_source(value)?;

        let Some(storage_app) = proxy_config_write_app(app_type) else {
            return Ok(());
        };

        self.ensure_proxy_config_row_exists(&storage_app)?;

        let conn = lock_conn!(self.conn);
        conn.execute(
            "UPDATE proxy_config SET
                pricing_model_source = ?2,
                updated_at = datetime('now')
             WHERE app_type = ?1",
            rusqlite::params![storage_app, trimmed],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 获取应用级代理配置
    pub async fn get_proxy_config_for_app(
        &self,
        app_type: &AppType,
    ) -> Result<AppProxyConfig, AppError> {
        let Some(storage_app) = proxy_config_read_app(app_type) else {
            return Ok(default_app_proxy_config(app_type));
        };

        let conn = lock_conn!(self.conn);
        let read = || {
            let mut stmt = conn.prepare_cached(
                "SELECT app_type, enabled, auto_failover_enabled,
                        max_retries, streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                        circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                        circuit_error_rate_threshold, circuit_min_requests
                 FROM proxy_config WHERE app_type = ?1"
            )?;
            stmt.query_row([&storage_app], |row| {
                Ok(AppProxyConfig {
                    app_type: row.get(0)?,
                    enabled: row.get::<_, i32>(1)? != 0,
                    auto_failover_enabled: row.get::<_, i32>(2)? != 0,
                    max_retries: row.get::<_, i64>(3)?.clamp(0, i64::from(u32::MAX)) as u32,
                    streaming_first_byte_timeout: row
                        .get::<_, i64>(4)?
                        .clamp(0, i64::from(u32::MAX))
                        as u32,
                    streaming_idle_timeout: row.get::<_, i64>(5)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                    non_streaming_timeout: row.get::<_, i64>(6)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                    circuit_failure_threshold: row.get::<_, i64>(7)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                    circuit_success_threshold: row.get::<_, i64>(8)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                    circuit_timeout_seconds: row.get::<_, i64>(9)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                    circuit_error_rate_threshold: row.get(10)?,
                    circuit_min_requests: row.get::<_, i64>(11)?.clamp(0, i64::from(u32::MAX))
                        as u32,
                })
            })
        };
        match read() {
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 旧库可能缺少新增应用，按应用补行并读回实际默认值。
                Self::seed_proxy_config_row(&conn, &storage_app)?;
                Ok(read()?)
            }
            result => Ok(result?),
        }
    }

    /// 更新应用级代理配置
    pub async fn update_proxy_config_for_app(
        &self,
        config: AppProxyConfig,
    ) -> Result<(), AppError> {
        let config_app = AppType::from_str(&config.app_type)
            .map_err(|_| AppError::InvalidInput(format!("无效应用类型: {}", config.app_type)))?;
        if proxy_config_read_app(&config_app).is_none() {
            return Err(AppError::InvalidInput(format!(
                "proxy_config 不支持应用类型 {config_app}"
            )));
        }

        let conn = lock_conn!(self.conn);

        Self::seed_proxy_config_row(&conn, &config_app)?;
        let previous_failover = conn.query_row(
            "SELECT auto_failover_enabled != 0 FROM proxy_config WHERE app_type = ?1",
            [&config.app_type],
            |row| row.get::<_, bool>(0),
        )?;
        let updated = conn
            .execute(
                "UPDATE proxy_config SET
                enabled = ?2,
                auto_failover_enabled = ?3,
                max_retries = ?4,
                streaming_first_byte_timeout = ?5,
                streaming_idle_timeout = ?6,
                non_streaming_timeout = ?7,
                circuit_failure_threshold = ?8,
                circuit_success_threshold = ?9,
                circuit_timeout_seconds = ?10,
                circuit_error_rate_threshold = ?11,
                circuit_min_requests = ?12,
                updated_at = datetime('now')
             WHERE app_type = ?1",
                rusqlite::params![
                    config.app_type,
                    if config.enabled { 1 } else { 0 },
                    if config.auto_failover_enabled { 1 } else { 0 },
                    i64::from(config.max_retries),
                    i64::from(config.streaming_first_byte_timeout),
                    i64::from(config.streaming_idle_timeout),
                    i64::from(config.non_streaming_timeout),
                    i64::from(config.circuit_failure_threshold),
                    i64::from(config.circuit_success_threshold),
                    i64::from(config.circuit_timeout_seconds),
                    config.circuit_error_rate_threshold,
                    i64::from(config.circuit_min_requests),
                ],
            )
            .map_err(|e| AppError::Database(e.to_string()))?;

        if updated == 0 {
            return Err(AppError::Database(format!(
                "proxy_config 中不存在应用类型 {}",
                config.app_type
            )));
        }

        if previous_failover != config.auto_failover_enabled {
            self.advance_route_revision(&config_app);
        }
        Ok(())
    }

    /// 确保指定 app_type 的 proxy_config 行存在（同步版本，用于 set_* 函数）
    ///
    /// 使用与 schema.rs seed 相同的 per-app 默认值
    fn ensure_proxy_config_row_exists(&self, app_type: &AppType) -> Result<(), AppError> {
        if !app_type.supports_local_proxy() {
            return Err(AppError::InvalidInput(format!(
                "proxy_config does not support app type {app_type}"
            )));
        }

        let conn = lock_conn!(self.conn);

        Self::seed_proxy_config_row(&conn, app_type)
    }

    fn seed_proxy_config_row(
        conn: &rusqlite::Connection,
        app_type: &AppType,
    ) -> Result<(), AppError> {
        // 根据 app_type 使用不同的默认值（与 schema.rs seed 保持一致）
        let (retries, fb_timeout, idle_timeout, cb_fail, cb_succ, cb_timeout, cb_rate, cb_min) =
            match app_type {
                AppType::Claude => (6, 90, 180, 8, 3, 90, 0.7, 15),
                AppType::Codex | AppType::OpenCode | AppType::Dsh | AppType::Agy => {
                    (3, 60, 120, 4, 2, 60, 0.6, 10)
                }
            };

        conn.execute(
            "INSERT OR IGNORE INTO proxy_config (
                app_type, max_retries,
                streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                circuit_error_rate_threshold, circuit_min_requests
            ) VALUES (?1, ?2, ?3, ?4, 600, ?5, ?6, ?7, ?8, ?9)",
            rusqlite::params![
                app_type,
                retries,
                fb_timeout,
                idle_timeout,
                cb_fail,
                cb_succ,
                cb_timeout,
                cb_rate,
                cb_min
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    /// 初始化当前支持本地代理的应用默认配置。
    ///
    /// 使用与 schema.rs seed 相同的 per-app 默认值
    async fn init_proxy_config_rows(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 使用与 schema.rs seed 相同的 per-app 默认值
        // claude: 更激进的重试和超时配置
        conn.execute(
            "INSERT OR IGNORE INTO proxy_config (
                app_type, max_retries,
                streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                circuit_error_rate_threshold, circuit_min_requests
            ) VALUES ('claude', 6, 90, 180, 600, 8, 3, 90, 0.7, 15)",
            [],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        // codex: 默认配置
        conn.execute(
            "INSERT OR IGNORE INTO proxy_config (
                app_type, max_retries,
                streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout,
                circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                circuit_error_rate_threshold, circuit_min_requests
            ) VALUES ('codex', 3, 60, 120, 600, 4, 2, 60, 0.6, 10),
                     ('dsh', 3, 60, 120, 600, 4, 2, 60, 0.6, 10),
                     ('agy', 3, 60, 120, 600, 4, 2, 60, 0.6, 10)",
            [],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    // ==================== Legacy Proxy Config (兼容旧代码) ====================

    /// 获取代理配置（兼容旧接口，返回 claude 行的配置）
    pub async fn get_proxy_config(&self) -> Result<ProxyConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT listen_address, listen_port, max_retries,
                        enable_logging,
                        streaming_first_byte_timeout, streaming_idle_timeout, non_streaming_timeout
                 FROM proxy_config WHERE app_type = 'claude'",
                [],
                |row| {
                    Ok(ProxyConfig {
                        listen_address: row.get(0)?,
                        listen_port: row.get::<_, i64>(1)?.clamp(0, i64::from(u16::MAX)) as u16,
                        max_retries: row.get::<_, i64>(2)?.clamp(0, i64::from(u8::MAX)) as u8,
                        request_timeout: 600, // 废弃字段，返回默认值
                        enable_logging: row.get::<_, i32>(3)? != 0,
                        live_takeover_active: false, // 废弃字段
                        streaming_first_byte_timeout: row.get::<_, i64>(4).unwrap_or(60).max(0)
                            as u64,
                        streaming_idle_timeout: row.get::<_, i64>(5).unwrap_or(120).max(0) as u64,
                        non_streaming_timeout: row.get::<_, i64>(6).unwrap_or(600).max(0) as u64,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，初始化默认配置
                self.init_proxy_config_rows().await?;
                Ok(ProxyConfig::default())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新代理配置（兼容旧接口，更新已有配置行的公共字段）
    pub async fn update_proxy_config(&self, config: ProxyConfig) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 更新已有配置行的公共字段
        conn.execute(
            "UPDATE proxy_config SET
                listen_address = ?1,
                listen_port = ?2,
                max_retries = ?3,
                enable_logging = ?4,
                streaming_first_byte_timeout = ?5,
                streaming_idle_timeout = ?6,
                non_streaming_timeout = ?7,
                updated_at = datetime('now')",
            rusqlite::params![
                config.listen_address,
                config.listen_port as i32,
                config.max_retries as i32,
                if config.enable_logging { 1 } else { 0 },
                i64::try_from(config.streaming_first_byte_timeout).unwrap_or(i64::MAX),
                i64::try_from(config.streaming_idle_timeout).unwrap_or(i64::MAX),
                i64::try_from(config.non_streaming_timeout).unwrap_or(i64::MAX),
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    // ==================== Provider Health ====================

    /// 获取Provider健康状态
    pub async fn get_provider_health(
        &self,
        provider_id: &str,
        app_type: &AppType,
    ) -> Result<ProviderHealth, AppError> {
        let result = {
            let conn = lock_conn!(self.conn);

            conn.query_row(
                "SELECT provider_id, app_type, is_healthy, consecutive_failures,
                        last_success_at, last_failure_at, last_error, updated_at
                 FROM provider_health
                 WHERE provider_id = ?1 AND app_type = ?2",
                rusqlite::params![provider_id, app_type],
                |row| {
                    Ok(ProviderHealth {
                        provider_id: row.get(0)?,
                        app_type: row.get(1)?,
                        is_healthy: row.get::<_, i64>(2)? != 0,
                        consecutive_failures: row.get(3)?,
                        last_success_at: row.get(4)?,
                        last_failure_at: row.get(5)?,
                        last_error: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                },
            )
        };

        match result {
            Ok(health) => Ok(health),
            // 缺少记录时视为健康（关闭后清空状态，再次打开时默认正常）
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(ProviderHealth {
                provider_id: provider_id.to_string(),
                app_type: app_type.to_string(),
                is_healthy: true,
                consecutive_failures: 0,
                last_success_at: None,
                last_failure_at: None,
                last_error: None,
                updated_at: chrono::Utc::now().to_rfc3339(),
            }),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// A single indexed lookup per requested ID within one statement. json_each
    /// avoids one bind variable per card (and SQLite's parameter limit).
    pub fn provider_health_badges(
        &self,
        app: &AppType,
        ids: &[String],
    ) -> Result<Vec<ProviderHealthBadge>, AppError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids = serde_json::to_string(ids).map_err(|e| AppError::Database(e.to_string()))?;
        let conn = lock_conn!(self.conn);
        let mut stmt = conn.prepare_cached(
            "SELECT item.value,
                    CASE WHEN h.provider_id IS NULL THEN 1 ELSE h.is_healthy END,
                    CASE WHEN h.provider_id IS NULL THEN 0 ELSE h.consecutive_failures END
             FROM json_each(?1) AS item LEFT JOIN provider_health AS h
             ON h.app_type = ?2 AND h.provider_id = item.value",
        )?;
        let rows = stmt.query_map(rusqlite::params![ids, app], |row| {
            Ok(ProviderHealthBadge {
                provider_id: row.get(0)?,
                is_healthy: row.get(1)?,
                consecutive_failures: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 更新Provider健康状态
    ///
    /// 使用默认阈值（5）判断是否健康，建议使用 `update_provider_health_with_threshold` 传入配置的阈值
    pub async fn update_provider_health(
        &self,
        provider_id: &str,
        app_type: &AppType,
        success: bool,
        error_msg: Option<String>,
    ) -> Result<(), AppError> {
        // 默认阈值与 CircuitBreakerConfig::default() 保持一致
        self.update_provider_health_with_threshold(provider_id, app_type, success, error_msg, 5)
            .await
    }

    /// 更新Provider健康状态（带阈值参数）
    ///
    /// # Arguments
    /// * `failure_threshold` - 连续失败多少次后标记为不健康
    pub async fn update_provider_health_with_threshold(
        &self,
        provider_id: &str,
        app_type: &AppType,
        success: bool,
        error_msg: Option<String>,
        failure_threshold: u32,
    ) -> Result<(), AppError> {
        let now = chrono::Utc::now().to_rfc3339();
        let conn = lock_conn!(self.conn);
        // 单条语句原子累加，复用预编译语句；避免每次结果先 SELECT、再 REPLACE
        // 并通过子查询回读时间戳。保留另一种结果的时间和 u32 饱和计数语义。
        // 非法历史计数通过 NOT NULL 约束拒绝，保持原先 u32 读取失败的行为。
        conn.prepare_cached(
            "INSERT INTO provider_health
             (provider_id, app_type, is_healthy, consecutive_failures,
              last_success_at, last_failure_at, last_error, updated_at)
             VALUES (?1, ?2, CASE WHEN ?3 THEN 1 ELSE 1 < ?4 END,
                     CASE WHEN ?3 THEN 0 ELSE 1 END,
                     CASE WHEN ?3 THEN ?6 END, CASE WHEN NOT ?3 THEN ?6 END, ?5, ?6)
             ON CONFLICT(provider_id, app_type) DO UPDATE SET
                 is_healthy = CASE WHEN ?3 THEN 1
                     ELSE MIN(provider_health.consecutive_failures + 1, ?7) < ?4 END,
                 consecutive_failures = CASE
                     WHEN typeof(provider_health.consecutive_failures) != 'integer'
                       OR provider_health.consecutive_failures NOT BETWEEN 0 AND ?7 THEN NULL
                     WHEN ?3 THEN 0
                     ELSE MIN(provider_health.consecutive_failures + 1, ?7) END,
                 last_success_at = COALESCE(excluded.last_success_at, provider_health.last_success_at),
                 last_failure_at = COALESCE(excluded.last_failure_at, provider_health.last_failure_at),
                 last_error = excluded.last_error,
                 updated_at = excluded.updated_at",
        )?
        .execute(rusqlite::params![
            provider_id,
            app_type,
            success,
            failure_threshold,
            error_msg,
            now,
            i64::from(u32::MAX),
        ])?;
        Ok(())
    }

    /// 重置Provider健康状态
    pub async fn reset_provider_health(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM provider_health WHERE provider_id = ?1 AND app_type = ?2",
            rusqlite::params![provider_id, app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Reset health status for provider {provider_id} (app: {app_type})");

        Ok(())
    }

    /// 清空指定应用的健康状态（关闭单个代理时使用）
    pub async fn clear_provider_health_for_app(&self, app_type: &AppType) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM provider_health WHERE app_type = ?1",
            [app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Cleared provider health records for app {app_type}");
        Ok(())
    }

    /// 清空所有Provider健康状态（代理停止时调用）
    pub async fn clear_all_provider_health(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute("DELETE FROM provider_health", [])
            .map_err(|e| AppError::Database(e.to_string()))?;

        log::debug!("Cleared all provider health records");
        Ok(())
    }

    // ==================== Circuit Breaker Config (Legacy Compatibility) ====================

    /// 获取熔断器配置（兼容旧接口，从 claude 行读取）
    ///
    /// 熔断器配置已合并到 proxy_config 表，每 app 独立
    /// 此方法保留用于兼容旧代码，建议使用 get_proxy_config_for_app
    pub async fn get_circuit_breaker_config(
        &self,
    ) -> Result<crate::proxy_config::CircuitBreakerConfig, AppError> {
        // 使用 block 限制 conn 的作用域，避免跨 await 持有锁
        let result = {
            let conn = lock_conn!(self.conn);
            conn.query_row(
                "SELECT circuit_failure_threshold, circuit_success_threshold, circuit_timeout_seconds,
                        circuit_error_rate_threshold, circuit_min_requests
                 FROM proxy_config WHERE app_type = 'claude'",
                [],
                |row| {
                    Ok(crate::proxy_config::CircuitBreakerConfig {
                        failure_threshold: row.get(0)?,
                        success_threshold: row.get(1)?,
                        timeout_seconds: row.get(2)?,
                        error_rate_threshold: row.get(3)?,
                        min_requests: row.get(4)?,
                    })
                },
            )
        };
        // conn 已在 block 结束时释放

        match result {
            Ok(config) => Ok(config),
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                // 如果不存在，初始化默认配置
                self.init_proxy_config_rows().await?;
                Ok(crate::proxy_config::CircuitBreakerConfig::default())
            }
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 更新熔断器配置（兼容旧接口，更新所有三行）
    ///
    /// 熔断器配置已合并到 proxy_config 表
    /// 此方法保留用于兼容旧代码，建议使用 update_proxy_config_for_app
    pub async fn update_circuit_breaker_config(
        &self,
        config: &crate::proxy_config::CircuitBreakerConfig,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        // 更新所有三行的熔断器配置
        conn.execute(
            "UPDATE proxy_config SET
                circuit_failure_threshold = ?1,
                circuit_success_threshold = ?2,
                circuit_timeout_seconds = ?3,
                circuit_error_rate_threshold = ?4,
                circuit_min_requests = ?5,
                updated_at = datetime('now')",
            rusqlite::params![
                config.failure_threshold,
                config.success_threshold,
                config.timeout_seconds,
                config.error_rate_threshold,
                config.min_requests,
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }

    // ==================== Live Backup ====================

    /// 保存 Live 配置备份
    pub async fn save_live_backup(
        &self,
        app_type: &AppType,
        config_json: &str,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);
        let now = chrono::Utc::now().to_rfc3339();

        conn.execute(
            "INSERT OR REPLACE INTO proxy_live_backup (app_type, original_config, backed_up_at)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![app_type, config_json, now],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已备份 {app_type} Live 配置");
        Ok(())
    }

    /// 检查是否存在任意 Live 配置备份
    pub async fn has_any_live_backup(&self) -> Result<bool, AppError> {
        let conn = lock_conn!(self.conn);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM proxy_live_backup", [], |row| {
                row.get(0)
            })
            .map_err(|e| AppError::Database(e.to_string()))?;
        Ok(count > 0)
    }

    /// 获取 Live 配置备份
    pub async fn get_live_backup(
        &self,
        app_type: &AppType,
    ) -> Result<Option<LiveBackup>, AppError> {
        let conn = lock_conn!(self.conn);

        let result = conn.query_row(
            "SELECT app_type, original_config, backed_up_at FROM proxy_live_backup WHERE app_type = ?1",
            rusqlite::params![app_type],
            |row| {
                Ok(LiveBackup {
                    app_type: row.get(0)?,
                    original_config: row.get(1)?,
                    backed_up_at: row.get(2)?,
                })
            },
        );

        match result {
            Ok(backup) => Ok(Some(backup)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(AppError::Database(e.to_string())),
        }
    }

    /// 删除 Live 配置备份
    pub async fn delete_live_backup(&self, app_type: &AppType) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "DELETE FROM proxy_live_backup WHERE app_type = ?1",
            rusqlite::params![app_type],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已删除 {app_type} Live 配置备份");
        Ok(())
    }

    /// 删除所有 Live 配置备份
    pub async fn delete_all_live_backups(&self) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute("DELETE FROM proxy_live_backup", [])
            .map_err(|e| AppError::Database(e.to_string()))?;

        log::info!("已删除所有 Live 配置备份");
        Ok(())
    }

    // ==================== Sync Methods for Tray Menu ====================

    /// 同步获取应用的 proxy 启用状态和自动故障转移状态
    ///
    /// 用于托盘菜单构建等同步场景
    /// 返回 (enabled, auto_failover_enabled)
    /// 同步读客户端连代理用的主机和端口（读不到时用默认值）：本机设了客户端地址
    /// （settings.json）就用它，否则是监听地址（交给 `proxy_origin` 处理 `0.0.0.0`）。
    /// 写进客户端文件的代理地址都按这个生成，不需要代理在运行。
    pub fn get_proxy_client_endpoint_sync(&self) -> (String, u16) {
        let fallback = || {
            let defaults = crate::proxy_config::ProxyConfig::default();
            (defaults.listen_address, defaults.listen_port)
        };
        let (listen_address, port) = match lock_recovering(&self.conn) {
            Ok(conn) => conn
                .query_row(
                    "SELECT listen_address, listen_port FROM proxy_config WHERE app_type = 'claude'",
                    [],
                    |row| {
                        let address = row.get::<_, String>(0)?;
                        let port = row.get::<_, i32>(1)?;
                        Ok((address, u16::try_from(port).ok()))
                    },
                )
                .map(|(address, port)| {
                    port.map(|port| (address, port)).unwrap_or_else(fallback)
                })
                .unwrap_or_else(|_| fallback()),
            Err(_) => fallback(),
        };
        let host = crate::settings::get_proxy_client_host().unwrap_or(listen_address);
        (host, port)
    }

    pub fn get_proxy_flags_sync(&self, app_type: &AppType) -> (bool, bool) {
        let conn = match lock_recovering(&self.conn) {
            Ok(c) => c,
            Err(_) => return (false, false),
        };

        conn.query_row(
            "SELECT enabled, auto_failover_enabled FROM proxy_config WHERE app_type = ?1",
            [app_type],
            |row| Ok((row.get::<_, i32>(0)? != 0, row.get::<_, i32>(1)? != 0)),
        )
        .unwrap_or((false, false))
    }

    /// 同步设置应用的 proxy 启用状态和自动故障转移状态
    ///
    /// 用于托盘菜单点击等同步场景
    pub fn set_proxy_flags_sync(
        &self,
        app_type: &AppType,
        enabled: bool,
        auto_failover_enabled: bool,
    ) -> Result<(), AppError> {
        let conn = lock_conn!(self.conn);

        conn.execute(
            "UPDATE proxy_config SET enabled = ?2, auto_failover_enabled = ?3, updated_at = datetime('now') WHERE app_type = ?1",
            rusqlite::params![
                app_type,
                if enabled { 1 } else { 0 },
                if auto_failover_enabled { 1 } else { 0 },
            ],
        )
        .map_err(|e| AppError::Database(e.to_string()))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::app_config::AppType;
    use crate::database::Database;
    use crate::error::AppError;

    fn health_database() -> Database {
        let db = Database::memory().unwrap();
        let provider = crate::provider::Provider::with_id(
            "health".into(),
            "Health".into(),
            serde_json::json!({}),
            None,
        );
        for app in [AppType::Claude, AppType::Codex] {
            db.save_provider(&app, &provider).unwrap();
        }
        db
    }

    #[tokio::test]
    async fn health_upsert_preserves_history_thresholds_and_app_isolation() {
        let db = health_database();
        let app = AppType::Claude;
        db.update_provider_health_with_threshold("health", &app, true, None, 2)
            .await
            .unwrap();
        let initial = db.get_provider_health("health", &app).await.unwrap();
        assert!(initial.is_healthy);
        assert_eq!(initial.consecutive_failures, 0);
        assert!(initial.last_success_at.is_some());
        assert!(initial.last_failure_at.is_none());

        for failures in 1..=2 {
            db.update_provider_health_with_threshold(
                "health",
                &app,
                false,
                Some("offline".into()),
                2,
            )
            .await
            .unwrap();
            let health = db.get_provider_health("health", &app).await.unwrap();
            assert_eq!(health.consecutive_failures, failures);
            assert_eq!(health.is_healthy, failures < 2);
            assert_eq!(health.last_success_at, initial.last_success_at);
            assert_eq!(health.last_failure_at.as_ref(), Some(&health.updated_at));
            assert_eq!(health.last_error.as_deref(), Some("offline"));
        }
        let failed = db.get_provider_health("health", &app).await.unwrap();
        db.update_provider_health_with_threshold("health", &app, true, None, 2)
            .await
            .unwrap();
        let recovered = db.get_provider_health("health", &app).await.unwrap();
        assert!(recovered.is_healthy);
        assert_eq!(recovered.consecutive_failures, 0);
        assert_eq!(recovered.last_failure_at, failed.last_failure_at);
        assert_eq!(
            recovered.last_success_at.as_ref(),
            Some(&recovered.updated_at)
        );
        assert!(recovered.last_error.is_none());

        db.update_provider_health_with_threshold("health", &AppType::Codex, false, None, 1)
            .await
            .unwrap();
        assert!(
            !db.get_provider_health("health", &AppType::Codex)
                .await
                .unwrap()
                .is_healthy
        );
        assert!(
            db.get_provider_health("health", &app)
                .await
                .unwrap()
                .is_healthy
        );
    }

    #[tokio::test]
    async fn health_upsert_saturates_and_a_rejected_write_leaves_the_row_intact() {
        let db = health_database();
        let app = AppType::Claude;
        db.update_provider_health("health", &app, false, Some("offline".into()))
            .await
            .unwrap();
        db.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE provider_health SET consecutive_failures = ?1 WHERE app_type = 'claude'",
                [i64::from(u32::MAX)],
            )
            .unwrap();
        db.update_provider_health_with_threshold("health", &app, false, None, u32::MAX)
            .await
            .unwrap();
        let saturated = db.get_provider_health("health", &app).await.unwrap();
        assert_eq!(saturated.consecutive_failures, u32::MAX);
        assert!(!saturated.is_healthy);

        db.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER reject_health_update BEFORE UPDATE ON provider_health
             BEGIN SELECT RAISE(ABORT, 'health write rejected'); END;",
            )
            .unwrap();
        assert!(db
            .update_provider_health("health", &app, true, None)
            .await
            .is_err());
        let after = db.get_provider_health("health", &app).await.unwrap();
        assert_eq!(after.consecutive_failures, saturated.consecutive_failures);
        assert_eq!(after.updated_at, saturated.updated_at);
        assert_eq!(after.last_success_at, saturated.last_success_at);
        assert!(db
            .update_provider_health("missing", &app, true, None)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn health_upsert_rejects_invalid_stored_counters_even_on_success() {
        let db = health_database();
        let app = AppType::Claude;
        db.update_provider_health("health", &app, true, None)
            .await
            .unwrap();
        for counter in ["-1", "4294967296", "'invalid'"] {
            db.conn.lock().unwrap().execute(
                &format!("UPDATE provider_health SET consecutive_failures = {counter} WHERE app_type = 'claude'"), [],
            ).unwrap();
            for success in [true, false] {
                assert!(db
                    .update_provider_health("health", &app, success, None)
                    .await
                    .is_err());
            }
        }
    }

    #[tokio::test]
    async fn proxy_defaults_only_seed_supported_apps_and_preserve_existing_rows() {
        let db = Database::memory().unwrap();
        let apps = || {
            let conn = db.conn.lock().unwrap();
            let mut query = conn
                .prepare("SELECT app_type FROM proxy_config ORDER BY app_type")
                .unwrap();
            let rows = query
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            rows
        };
        assert_eq!(apps(), ["agy", "claude", "codex", "dsh", "opencode"]);
        db.conn
            .lock()
            .unwrap()
            .execute("DELETE FROM proxy_config WHERE app_type = 'agy'", [])
            .unwrap();
        let agy = db.get_proxy_config_for_app(&AppType::Agy).await.unwrap();
        assert!(!agy.enabled && !agy.auto_failover_enabled);
        assert_eq!(agy.max_retries, 3);
        assert_eq!(apps(), ["agy", "claude", "codex", "dsh", "opencode"]);
        {
            let conn = db.conn.lock().unwrap();
            conn.execute(
                "DELETE FROM proxy_config WHERE app_type IN ('claude', 'agy')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO proxy_config (app_type, max_retries) VALUES ('grokbuild', 42)",
                [],
            )
            .unwrap();
        }
        let claude = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        assert_eq!(claude.max_retries, 6);
        let mut updated = agy;
        updated.max_retries = 7;
        db.update_proxy_config_for_app(updated).await.unwrap();
        db.init_proxy_config_rows().await.unwrap();
        assert_eq!(
            db.get_proxy_config_for_app(&AppType::Agy)
                .await
                .unwrap()
                .max_retries,
            7
        );
        assert_eq!(
            apps(),
            ["agy", "claude", "codex", "dsh", "grokbuild", "opencode"]
        );
        let retries: i64 = db
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT max_retries FROM proxy_config WHERE app_type = 'grokbuild'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(retries, 42);
    }

    #[tokio::test]
    async fn provider_proxy_config_reads_defaults_and_clamps_integer_boundaries() {
        let db = Database::memory().unwrap();
        assert!(db.get_proxy_config().await.is_ok());
        let mut config = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        config.max_retries = u32::MAX;
        config.streaming_first_byte_timeout = u32::MAX;
        db.update_proxy_config_for_app(config).await.unwrap();
        let saved = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        assert_eq!(saved.max_retries, u32::MAX);
        assert_eq!(saved.streaming_first_byte_timeout, u32::MAX);
        assert_eq!(
            db.get_proxy_config()
                .await
                .unwrap()
                .streaming_first_byte_timeout,
            u64::from(u32::MAX)
        );
        db.conn.lock().unwrap().execute(
            "UPDATE proxy_config SET max_retries = -1, streaming_first_byte_timeout = ?1 WHERE app_type = 'claude'",
            [i64::MAX],
        ).unwrap();
        let saved = db.get_proxy_config_for_app(&AppType::Claude).await.unwrap();
        assert_eq!(saved.max_retries, 0);
        assert_eq!(saved.streaming_first_byte_timeout, u32::MAX);
    }

    #[test]
    fn sync_client_endpoint_falls_back_for_out_of_range_ports_without_wrapping() {
        let db = Database::memory().unwrap();
        let default_port = crate::proxy_config::ProxyConfig::default().listen_port;
        for (stored, expected) in [(-1, default_port), (0, 0), (u16::MAX as i32, u16::MAX)] {
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE proxy_config SET listen_port = ?1 WHERE app_type = 'claude'",
                    [stored],
                )
                .unwrap();
            assert_eq!(db.get_proxy_client_endpoint_sync().1, expected, "{stored}");
        }

        for stored in [u16::MAX as i32 + 1, 70_000] {
            db.conn
                .lock()
                .unwrap()
                .execute(
                    "UPDATE proxy_config SET listen_port = ?1 WHERE app_type = 'claude'",
                    [stored],
                )
                .unwrap();
            assert_eq!(
                db.get_proxy_client_endpoint_sync().1,
                default_port,
                "{stored}"
            );
        }
    }

    #[tokio::test]
    async fn test_pricing_model_source_round_trip_and_validation() -> Result<(), AppError> {
        let db = Database::memory()?;

        let default = db.get_pricing_model_source(&AppType::Claude).await?;
        assert_eq!(default, "response");

        db.set_pricing_model_source(&AppType::Claude, "request")
            .await?;
        let updated = db.get_pricing_model_source(&AppType::Claude).await?;
        assert_eq!(updated, "request");

        let err = db
            .set_pricing_model_source(&AppType::Claude, "invalid")
            .await
            .unwrap_err();
        // AppError::localized returns AppError::Localized variant
        assert!(matches!(
            err,
            AppError::Localized {
                key: "error.invalidPricingMode",
                ..
            }
        ));

        Ok(())
    }
}
