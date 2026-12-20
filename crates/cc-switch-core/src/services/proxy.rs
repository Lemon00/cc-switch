//! 代理服务业务逻辑层
//!
//! 提供代理服务器的启动、停止和配置管理

use crate::app_config::AppType;
use crate::config::{get_claude_settings_path, read_json_file};
use crate::database::Database;
use crate::provider::Provider;
use crate::proxy::server::ProxyServer;
use crate::proxy::types::*;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::live::project::claude::PROXY_TOKEN_PLACEHOLDER;

#[derive(Clone)]
pub struct ProxyService {
    db: Arc<Database>,
    server: Arc<RwLock<Option<ProxyServer>>>,
    /// Serializes the complete start/stop/reconfigure operation across clones.
    lifecycle: Arc<tokio::sync::Mutex<()>>,
    /// 前端钩子（事件、OAuth、托盘刷新、故障转移状态），GUI/CLI 在
    /// AppState 建好后注入；默认全部是 no-op/None。
    hooks: Arc<RwLock<crate::runtime_hooks::FrontendHooks>>,
}

/// 重启失败时写回库的那份配置：设置页只动四个全局字段，旧接口是整份七个字段。
enum SavedProxyConfig {
    Global(GlobalProxyConfig),
    Legacy(ProxyConfig),
}

impl SavedProxyConfig {
    async fn write(&self, db: &Database) -> Result<(), String> {
        match self {
            Self::Global(config) => db.update_global_proxy_config(config.clone()).await,
            Self::Legacy(config) => db.update_proxy_config(config.clone()).await,
        }
        .map_err(|e| format!("恢复原代理配置失败: {e}"))
    }
}

/// 客户端连接代理用的地址。`host` 是设置里的客户端地址，没设时是监听地址，后者可能是
/// `0.0.0.0` / `::`（监听所有网卡），客户端连不上这个地址，改用本机回环；IPv6 加方括号。
pub fn proxy_origin(host: &str, listen_port: u16) -> String {
    let host = match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        other => other,
    };
    if host.contains(':') && !host.starts_with('[') {
        format!("http://[{host}]:{listen_port}")
    } else {
        format!("http://{host}:{listen_port}")
    }
}

impl ProxyService {
    /// Verify the configured listener through CC Switch's status contract, including
    /// its bound address and port. A TCP connection or a generic health response is
    /// insufficient: another program may own the port. This also recognizes a
    /// desktop-owned proxy without requiring the CLI daemon's PID file.
    pub async fn listener_ready(&self) -> Result<bool, String> {
        let config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|error| error.to_string())?;
        self.listener_ready_for(&config).await
    }

    pub async fn listener_ready_for(
        &self,
        config: &crate::proxy_config::GlobalProxyConfig,
    ) -> Result<bool, String> {
        if config.listen_port == 0 {
            return Ok(false);
        }
        let address = config.listen_address.trim().trim_matches(['[', ']']);
        let address = if address.eq_ignore_ascii_case("localhost") || address.is_empty() {
            "127.0.0.1"
        } else {
            address
        };
        let Ok(listen_ip) = address.parse::<std::net::IpAddr>() else {
            return Ok(false);
        };
        let url = format!("{}/status", proxy_origin(address, config.listen_port));
        // Listener verification must not use an outbound/environment proxy or
        // accept a redirect to a different service. Bound both time and body size.
        let client = crate::proxy::http_client::direct_no_redirect_client()?;
        let mut request = client.get(&url).timeout(std::time::Duration::from_secs(1));
        if !listen_ip.is_unspecified() && !listen_ip.to_canonical().is_loopback() {
            // A separately started daemon may have just generated the LAN token.
            // Read its persisted value instead of relying on this process's cache.
            if crate::config::get_app_config_dir()
                .join("settings.json")
                .try_exists()
                .map_err(|error| error.to_string())?
            {
                crate::settings::reload_settings().map_err(|error| error.to_string())?;
            }
            if let Some(token) = crate::settings::get_settings().proxy_lan_token {
                request = request.header("x-cc-switch-token", token);
            }
        }
        let Ok(response) = request.send().await else {
            return Ok(false);
        };
        if response.status() != reqwest::StatusCode::OK {
            return Ok(false);
        }
        let Ok(body) = crate::proxy::http_client::read_body_with_limit(response, 64 * 1024).await
        else {
            return Ok(false);
        };
        let Ok(status) = serde_json::from_slice::<ProxyStatus>(&body) else {
            return Ok(false);
        };
        Ok(status.running
            && status.port == config.listen_port
            && status.address.parse::<std::net::IpAddr>().ok() == Some(listen_ip))
    }

    pub async fn save_app_parameters(
        state: &crate::store::AppState,
        mut config: AppProxyConfig,
    ) -> Result<(), String> {
        let app: AppType = config
            .app_type
            .parse()
            .map_err(|error| format!("无效的应用类型: {error}"))?;
        if !app.supports_local_proxy() {
            return Err(format!("{} 不支持本地路由", app.as_str()));
        }
        let _guard = crate::mode::controller::lock_settled(state, &app)
            .await
            .map_err(|error| error.to_string())?;
        config.app_type = app.as_str().to_owned();
        config.enabled = crate::mode::current::is_proxy(&app).map_err(|e| e.to_string())?;
        config.auto_failover_enabled = state
            .db
            .get_proxy_config_for_app(&app)
            .await
            .map_err(|error| error.to_string())?
            .auto_failover_enabled;
        let circuit = crate::proxy::CircuitBreakerConfig::from(&config);
        state
            .db
            .update_proxy_config_for_app(config)
            .await
            .map_err(|error| error.to_string())?;
        state
            .proxy_service
            .update_circuit_breaker_config_for_app(&app, circuit)
            .await
    }

    pub fn new(db: Arc<Database>) -> Self {
        Self {
            db,
            server: Arc::new(RwLock::new(None)),
            lifecycle: Arc::new(tokio::sync::Mutex::new(())),
            hooks: Arc::new(RwLock::new(crate::runtime_hooks::FrontendHooks::default())),
        }
    }

    /// Publish the runtime level only after the preference has been persisted.
    pub fn configure_logging(
        &self,
        config: &crate::proxy_config::LogConfig,
    ) -> Result<(), crate::error::AppError> {
        self.db.set_log_config(config)?;
        log::set_max_level(config.to_level_filter());
        Ok(())
    }

    /// Attach host capabilities after AppState initialization.
    pub fn set_hooks(&self, hooks: crate::runtime_hooks::FrontendHooks) {
        crate::block_on(async {
            *self.hooks.write().await = hooks;
        });
    }

    /// 启动代理服务器。成功、失败都让托盘比对一次（图标圆点、问题区、「退出」的后果跟着变）。
    pub async fn start(&self) -> Result<ProxyServerInfo, String> {
        let _lifecycle = self.lifecycle.lock().await;
        let result = self.start_server().await;
        drop(_lifecycle);
        self.notify_tray().await;
        result
    }

    /// 停止代理服务器。同 [`Self::start`]，结束后让托盘比对一次。
    pub async fn stop(&self) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().await;
        let result = self.stop_server().await;
        drop(_lifecycle);
        self.notify_tray().await;
        result
    }

    /// 托盘在后台线程比对、变了才重建，这里不等它。CLI 不注入钩子则跳过。
    async fn notify_tray(&self) {
        // 先把回调 clone 出来再调用：`if let` 的临时读锁在 2021 edition 里会活
        // 到块尾，`refresh()` 若（间接）再碰 hooks 的写锁就自锁。
        let refresh = self.hooks.read().await.tray_refresh.clone();
        if let Some(refresh) = refresh {
            refresh();
        }
    }

    async fn start_server(&self) -> Result<ProxyServerInfo, String> {
        // Read the previous flag; publish enabled only after a successful start.
        let mut global_config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

        // 2. 获取配置
        let config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        // 3. 若已在运行：确保持久化状态（如需要）并返回当前信息
        if let Some(server) = self.server.read().await.as_ref() {
            let status = server.get_status().await;
            if !global_config.proxy_enabled {
                global_config.proxy_enabled = true;
                self.db
                    .update_global_proxy_config(global_config)
                    .await
                    .map_err(|e| format!("更新代理总开关失败: {e}"))?;
            }
            return Ok(ProxyServerInfo {
                address: status.address,
                port: status.port,
                // 无法精确取回首次启动时间，返回当前时间用于 UI 展示即可
                started_at: chrono::Utc::now().to_rfc3339(),
            });
        }

        // 4. 创建并启动服务器
        let hooks = self.hooks.read().await.clone();
        let server = ProxyServer::new(config.clone(), self.db.clone(), hooks);
        let info = server
            .start()
            .await
            .map_err(|e| format!("启动代理服务器失败: {e}"))?;
        if let Err(e) = self
            .persist_ephemeral_listen_port_if_needed(&config, info.port)
            .await
        {
            let _ = server.stop().await;
            return Err(e);
        }

        // Publish the enabled flag only after binding and persisting the port.
        // A failed start must not claim the proxy is enabled on the next launch.
        if !global_config.proxy_enabled {
            global_config.proxy_enabled = true;
            global_config.listen_port = info.port;
            if let Err(error) = self.db.update_global_proxy_config(global_config).await {
                let _ = server.stop().await;
                return Err(format!("更新代理总开关失败: {error}"));
            }
        }

        // 5. 保存服务器实例
        *self.server.write().await = Some(server);

        log::info!("代理服务器已启动: {}:{}", info.address, info.port);
        Ok(info)
    }

    async fn persist_ephemeral_listen_port_if_needed(
        &self,
        config: &ProxyConfig,
        actual_port: u16,
    ) -> Result<(), String> {
        if config.listen_port != 0 {
            return Ok(());
        }

        // 端口是全局字段，不能通过旧接口回写各应用独立的重试和超时配置。
        let mut resolved_config = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;
        resolved_config.listen_port = actual_port;
        self.db
            .update_global_proxy_config(resolved_config)
            .await
            .map_err(|e| format!("保存动态代理端口失败: {e}"))
    }

    /// 各应用是否处于代理模式（读设备本地的模式状态，不读会随云同步的
    /// `proxy_config.enabled`）。
    pub async fn get_takeover_status(&self) -> Result<ProxyTakeoverStatus, String> {
        let [claude, codex, opencode, dsh, agy] =
            crate::mode::current::proxy_flags(crate::mode::controller::PROXY_APPS)
                .map_err(|error| error.to_string())?;
        Ok(ProxyTakeoverStatus {
            claude,
            codex,
            dsh,
            agy,
            opencode,
        })
    }

    /// 把代理的上游指向 `provider`（状态面板里的「使用中」）。
    pub async fn set_active_target(&self, app_type: &AppType, provider: &Provider) {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .set_active_target(app_type.as_str(), &provider.id, &provider.name)
                .await;
        }
    }

    pub async fn emit(&self, event: &str, payload: Value) {
        self.hooks.read().await.sink.emit(event, payload);
    }

    async fn stop_server(&self) -> Result<(), String> {
        if let Some(server) = self.server.write().await.take() {
            server
                .stop()
                .await
                .map_err(|e| format!("停止代理服务器失败: {e}"))?;

            // 停止时设置 proxy_enabled = false
            let mut global_config = self
                .db
                .get_global_proxy_config()
                .await
                .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

            if global_config.proxy_enabled {
                global_config.proxy_enabled = false;
                if let Err(e) = self.db.update_global_proxy_config(global_config).await {
                    log::warn!("更新代理总开关失败: {e}");
                }
            }

            log::info!("代理服务器已停止");
            Ok(())
        } else {
            Err("代理服务器未运行".to_string())
        }
    }

    /// 构造写入 Live 的代理地址（处理 0.0.0.0 / IPv6 等特殊情况）
    pub async fn build_proxy_urls(&self) -> Result<(String, String), String> {
        let config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        let mut listen_port = config.listen_port;
        if let Some(server) = self.server.read().await.as_ref() {
            let status = server.get_status().await;
            if status.running {
                listen_port = status.port;
            }
        }
        if listen_port == 0 {
            return Err("代理监听端口为 0，但代理服务器尚未运行，无法生成接管地址".to_string());
        }

        let host = crate::settings::get_proxy_client_host().unwrap_or(config.listen_address);
        let proxy_url = proxy_origin(&host, listen_port);
        let proxy_codex_base_url = format!("{proxy_url}/v1");
        Ok((proxy_url, proxy_codex_base_url))
    }

    /// 客户端文件里有没有接管占位符 `PROXY_MANAGED`（旧版接管的遗留物，或新版接上代理
    /// 时写的契约）。Codex 的官方路由不带占位符，按指向本地代理的地址认。
    pub fn live_has_proxy_placeholder(&self, app_type: &AppType) -> bool {
        match app_type {
            AppType::Dsh => crate::dsh_config::router_present(),
            AppType::Claude => match self.read_claude_live() {
                Ok(config) => Self::is_claude_live_taken_over(&config),
                Err(_) => false,
            },
            AppType::Codex => {
                match self.read_codex_live() {
                    Ok(config) => Self::is_codex_live_taken_over(&config)
                        || config
                            .get("config")
                            .and_then(|v| v.as_str())
                            .is_some_and(|text| {
                                crate::services::provider::codex_direct::routes_official_to_proxy(
                                    &self.db, text,
                                )
                            }),
                    Err(_) => false,
                }
            }

            AppType::Agy => {
                let path = crate::agy_config::gateway_config_path();
                std::fs::read(path)
                    .ok()
                    .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
                    .is_some_and(|doc| Self::is_agy_live_taken_over(&doc))
            }

            _ => false,
        }
    }

    /// 一份配置（客户端文件或供应商行）里有没有接管占位符：行里带着它的是旧版接管期间
    /// 被导入的残留，不能照写回 live，否则客户端会一直指着已经不在的本地代理。
    pub fn config_has_proxy_placeholder(app_type: &AppType, config: &Value) -> bool {
        match app_type {
            AppType::Claude => Self::is_claude_live_taken_over(config),
            AppType::Codex => Self::is_codex_live_taken_over(config),
            AppType::Agy => Self::is_agy_config_taken_over(config),

            _ => false,
        }
    }

    fn is_agy_live_taken_over(doc: &Value) -> bool {
        doc.pointer("/gateway/enabled").and_then(Value::as_bool) == Some(true)
            && doc.pointer("/gateway/apiKey").and_then(Value::as_str)
                == Some(PROXY_TOKEN_PLACEHOLDER)
    }

    fn is_agy_config_taken_over(config: &Value) -> bool {
        config
            .pointer("/env/GEMINI_API_KEY")
            .and_then(Value::as_str)
            == Some(PROXY_TOKEN_PLACEHOLDER)
            || config.pointer("/gateway/apiKey").and_then(Value::as_str)
                == Some(PROXY_TOKEN_PLACEHOLDER)
    }

    /// 是否有应用处于代理模式
    pub async fn is_takeover_active(&self) -> Result<bool, String> {
        let status = self.get_takeover_status().await?;
        Ok(status.claude || status.codex || status.dsh || status.agy)
    }

    fn is_claude_live_taken_over(config: &Value) -> bool {
        let env = match config.get("env").and_then(|v| v.as_object()) {
            Some(env) => env,
            None => return false,
        };

        for key in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_API_KEY",
            "OPENROUTER_API_KEY",
            "OPENAI_API_KEY",
        ] {
            if env.get(key).and_then(|v| v.as_str()) == Some(PROXY_TOKEN_PLACEHOLDER) {
                return true;
            }
        }

        false
    }

    fn codex_live_has_proxy_placeholder(config: &Value) -> bool {
        if config
            .get("auth")
            .and_then(|v| v.as_object())
            .and_then(|auth| auth.get("OPENAI_API_KEY"))
            .and_then(|v| v.as_str())
            == Some(PROXY_TOKEN_PLACEHOLDER)
        {
            return true;
        }

        config
            .get("config")
            .and_then(|v| v.as_str())
            .and_then(crate::codex_config::extract_codex_experimental_bearer_token)
            .as_deref()
            == Some(PROXY_TOKEN_PLACEHOLDER)
    }

    fn is_codex_live_taken_over(config: &Value) -> bool {
        Self::codex_live_has_proxy_placeholder(config)
            || config
                .get("config")
                .and_then(|v| v.as_str())
                .is_some_and(crate::codex_config::codex_config_has_official_proxy_route)
    }

    // ==================== Live 配置读写辅助方法 ====================

    fn read_claude_live(&self) -> Result<Value, String> {
        let path = get_claude_settings_path();
        if !path.exists() {
            return Err("Claude 配置文件不存在".to_string());
        }

        let mut value: Value =
            read_json_file(&path).map_err(|e| format!("读取 Claude 配置失败: {e}"))?;

        if value.is_null() {
            value = json!({});
        }

        if !value.is_object() {
            let kind = match &value {
                Value::Null => "null",
                Value::Bool(_) => "boolean",
                Value::Number(_) => "number",
                Value::String(_) => "string",
                Value::Array(_) => "array",
                Value::Object(_) => "object",
            };
            return Err(format!(
                "Claude 配置文件格式错误：根节点必须是 JSON 对象（当前为 {kind}），路径: {}",
                path.display()
            ));
        }

        Ok(value)
    }

    fn read_codex_live(&self) -> Result<Value, String> {
        crate::codex_config::read_codex_live_settings()
            .map_err(|e| format!("读取 Codex Live 配置失败: {e}"))
    }

    // ==================== 原有方法 ====================

    /// 获取服务器状态
    pub async fn get_status(&self) -> Result<ProxyStatus, String> {
        if let Some(server) = self.server.read().await.as_ref() {
            Ok(server.get_status().await)
        } else {
            // 服务器未运行时返回默认状态
            Ok(ProxyStatus {
                running: false,
                ..Default::default()
            })
        }
    }

    /// 获取代理配置
    pub async fn get_config(&self) -> Result<ProxyConfig, String> {
        self.db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))
    }

    /// 更新代理配置（旧接口：七个字段整份写进四行）。返回代理是否因地址或端口变了而重启：
    /// 重启后调用方要按新地址重写接上代理的客户端（`mode::controller::resync_route`）。
    pub async fn update_config(&self, config: &ProxyConfig) -> Result<bool, String> {
        let _lifecycle = self.lifecycle.lock().await;
        // 记录旧配置用于判定是否需要重启
        let previous = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        // 保存到数据库（保持 live_takeover_active 状态不变）
        let mut new_config = config.clone();
        new_config.live_takeover_active = previous.live_takeover_active;

        self.db
            .update_proxy_config(new_config.clone())
            .await
            .map_err(|e| format!("保存代理配置失败: {e}"))?;

        // 判断是否需要重启（地址或端口变更）
        let require_restart = new_config.listen_address != previous.listen_address
            || new_config.listen_port != previous.listen_port;
        self.apply_saved_config(require_restart, SavedProxyConfig::Legacy(previous))
            .await
    }

    /// 设置页「保存并重启服务」：只写四个全局字段。各应用自己的重试次数和超时不碰——
    /// [`Self::update_config`] 走的旧 DAO 读的是 claude 行、写的是四行，会把 claude 的
    /// 应用级字段广播给其他三家。返回值同 [`Self::update_config`]。
    pub async fn update_global_config(&self, config: &GlobalProxyConfig) -> Result<bool, String> {
        let _lifecycle = self.lifecycle.lock().await;
        let previous = self
            .db
            .get_global_proxy_config()
            .await
            .map_err(|e| format!("获取全局代理配置失败: {e}"))?;

        self.db
            .update_global_proxy_config(config.clone())
            .await
            .map_err(|e| format!("保存全局代理配置失败: {e}"))?;

        let require_restart = config.listen_address != previous.listen_address
            || config.listen_port != previous.listen_port;
        self.apply_saved_config(require_restart, SavedProxyConfig::Global(previous))
            .await
    }

    /// 让运行中的服务用上刚写进库的配置：地址或端口变了就重启（返回 true），否则实时应用。
    /// 服务没在跑时什么都不做。新地址绑不上就把 `previous` 写回库、按旧地址重新拉起，让
    /// 「保存失败」就是什么都没变：服务停着不管的话，下一次保存会因为没在跑而假成功，
    /// 客户端也还指着旧地址。
    async fn apply_saved_config(
        &self,
        require_restart: bool,
        previous: SavedProxyConfig,
    ) -> Result<bool, String> {
        let mut server_guard = self.server.write().await;
        if server_guard.is_none() {
            return Ok(false);
        }
        let new_config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;

        if !require_restart {
            if let Some(server) = server_guard.as_ref() {
                server.apply_runtime_config(&new_config).await;
                log::info!("代理配置已实时应用，无需重启代理服务器");
            }
            return Ok(false);
        }

        if let Some(server) = server_guard.take() {
            server
                .stop()
                .await
                .map_err(|e| format!("重启前停止代理服务器失败: {e}"))?;
        }

        let error = match self.start_with(&new_config).await {
            Ok(server) => {
                *server_guard = Some(server);
                log::info!("代理配置已更新，服务器已自动重启应用最新配置");
                return Ok(true);
            }
            Err(error) => format!("重启代理服务器失败: {error}"),
        };

        log::warn!("{error}，恢复原配置并重新启动");
        match self.restore_and_start(previous).await {
            Ok(server) => {
                *server_guard = Some(server);
                Err(format!("{error}；已按原配置重新启动"))
            }
            Err(restore_error) => Err(format!("{error}；恢复原配置也失败: {restore_error}")),
        }
    }

    /// 按 `config` 起一个新服务，动态端口回写进库。
    async fn start_with(&self, config: &ProxyConfig) -> Result<ProxyServer, String> {
        let hooks = self.hooks.read().await.clone();
        let server = ProxyServer::new(config.clone(), self.db.clone(), hooks);
        let info = server.start().await.map_err(|e| e.to_string())?;
        if let Err(e) = self
            .persist_ephemeral_listen_port_if_needed(config, info.port)
            .await
        {
            let _ = server.stop().await;
            return Err(e);
        }
        Ok(server)
    }

    async fn restore_and_start(&self, previous: SavedProxyConfig) -> Result<ProxyServer, String> {
        previous.write(&self.db).await?;
        let config = self
            .db
            .get_proxy_config()
            .await
            .map_err(|e| format!("获取代理配置失败: {e}"))?;
        self.start_with(&config).await
    }

    /// 检查服务器是否正在运行
    pub async fn is_running(&self) -> bool {
        self.server.read().await.is_some()
    }

    /// 同 [`Self::is_running`]，但不等锁：托盘菜单这种同步路径用。正在启动 / 停止、拿不到锁时
    /// 为 `None`（按「不知道」处理，不报问题）。
    pub fn running_now(&self) -> Option<bool> {
        self.server.try_read().ok().map(|server| server.is_some())
    }

    /// 热更新熔断器配置
    ///
    /// 如果代理服务器正在运行，将新配置应用到所有已创建的熔断器实例
    pub async fn update_circuit_breaker_configs(
        &self,
        config: crate::proxy::CircuitBreakerConfig,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server.update_circuit_breaker_configs(config).await;
            log::info!("已热更新运行中的熔断器配置");
        } else {
            log::debug!("代理服务器未运行，熔断器配置将在下次启动时生效");
        }
        Ok(())
    }

    /// 热更新指定应用的熔断器配置
    pub async fn update_circuit_breaker_config_for_app(
        &self,
        app_type: &crate::app_config::AppType,
        config: crate::proxy::CircuitBreakerConfig,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .update_circuit_breaker_config_for_app(app_type, config)
                .await;
            log::info!("已热更新 {app_type} 运行中的熔断器配置");
        } else {
            log::debug!("{app_type} 熔断器配置将在下次代理启动时生效");
        }
        Ok(())
    }

    /// 重置指定 Provider 的熔断器
    ///
    /// 如果代理服务器正在运行，立即重置内存中的熔断器状态
    pub async fn reset_provider_circuit_breaker(
        &self,
        provider_id: &str,
        app_type: &str,
    ) -> Result<(), String> {
        if let Some(server) = self.server.read().await.as_ref() {
            server
                .reset_provider_circuit_breaker(provider_id, app_type)
                .await;
            log::info!("已重置 Provider {provider_id} (app: {app_type}) 的熔断器");
        }
        Ok(())
    }

    /// 移出故障转移队列：DB 清掉它的健康状态，运行中的路由也丢掉它的熔断器，
    /// 再加回队列时路由和卡片显示的一样是健康的。
    pub async fn remove_from_failover_queue(
        &self,
        app_type: &crate::app_config::AppType,
        provider_id: &str,
    ) -> Result<(), crate::error::AppError> {
        self.db.remove_from_failover_queue(app_type, provider_id)?;
        self.forget_circuit_breakers(app_type.as_str(), Some(provider_id))
            .await;
        Ok(())
    }

    /// 清掉一个应用的健康状态，DB 和运行中路由的熔断器一起清。
    pub async fn clear_provider_health_for_app(
        &self,
        app_type: &crate::app_config::AppType,
    ) -> Result<(), crate::error::AppError> {
        self.db.clear_provider_health_for_app(app_type).await?;
        self.forget_circuit_breakers(app_type.as_str(), None).await;
        Ok(())
    }

    async fn forget_circuit_breakers(&self, app_type: &str, provider_id: Option<&str>) {
        if let Some(server) = self.server.read().await.as_ref() {
            server.forget_circuit_breakers(app_type, provider_id).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_starts_share_one_listener_and_stop_releases_it() {
        let db = Arc::new(Database::memory().unwrap());
        let service = ProxyService::new(db.clone());
        let mut config = db.get_global_proxy_config().await.unwrap();
        config.listen_port = 0;
        config.proxy_enabled = false;
        db.update_global_proxy_config(config).await.unwrap();
        let other = service.clone();
        let hooks = service.hooks.write().await;
        let first = service.start();
        let second = other.start();
        tokio::pin!(first, second);
        assert!(matches!(
            futures::poll!(&mut first),
            std::task::Poll::Pending
        ));
        assert!(matches!(
            futures::poll!(&mut second),
            std::task::Poll::Pending
        ));
        drop(hooks);
        let (first, second) = tokio::join!(first, second);
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(first.port, second.port);
        assert!(db.get_global_proxy_config().await.unwrap().proxy_enabled);
        service.stop().await.unwrap();
        assert!(!db.get_global_proxy_config().await.unwrap().proxy_enabled);
        let _rebound = tokio::net::TcpListener::bind(("127.0.0.1", first.port))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn failed_start_keeps_the_global_switch_disabled() {
        let db = Arc::new(Database::memory().unwrap());
        let service = ProxyService::new(db.clone());
        let blocker = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = db.get_global_proxy_config().await.unwrap();
        config.listen_port = blocker.local_addr().unwrap().port();
        config.proxy_enabled = false;
        db.update_global_proxy_config(config).await.unwrap();
        assert!(service.start().await.is_err());
        assert!(!service.is_running().await);
        assert!(!db.get_global_proxy_config().await.unwrap().proxy_enabled);
    }
    async fn seed_distinct_app_proxy_configs(db: &Database) -> Vec<Value> {
        let mut configs = Vec::new();
        for (app, retries) in [(AppType::Claude, 6), (AppType::Codex, 0)] {
            let mut config = db.get_proxy_config_for_app(&app).await.unwrap();
            config.enabled = retries % 2 == 0;
            config.auto_failover_enabled = retries % 2 != 0;
            config.max_retries = retries;
            config.streaming_first_byte_timeout = 30 + retries;
            config.streaming_idle_timeout = 90 + retries;
            config.non_streaming_timeout = 300 + retries;
            config.circuit_failure_threshold = 5 + retries;
            configs.push(serde_json::to_value(&config).unwrap());
            db.update_proxy_config_for_app(config).await.unwrap();
        }
        configs
    }

    async fn assert_app_proxy_configs_unchanged(db: &Database, configs: &[Value]) {
        for expected in configs {
            let app: AppType = expected["appType"].as_str().unwrap().parse().unwrap();
            let actual = db.get_proxy_config_for_app(&app).await.unwrap();
            assert_eq!(serde_json::to_value(actual).unwrap(), *expected, "{app}");
        }
    }

    #[tokio::test]
    async fn ephemeral_port_preserves_app_proxy_configs() {
        let db = Arc::new(Database::memory().unwrap());
        let configs = seed_distinct_app_proxy_configs(&db).await;
        let service = ProxyService::new(db.clone());
        let mut config = db.get_proxy_config().await.unwrap();
        config.listen_port = 0;
        let mut expected_global = db.get_global_proxy_config().await.unwrap();
        expected_global.listen_port = 23456;

        service
            .persist_ephemeral_listen_port_if_needed(&config, 23456)
            .await
            .unwrap();

        assert_app_proxy_configs_unchanged(&db, &configs).await;
        assert_eq!(
            serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
            serde_json::to_value(expected_global).unwrap()
        );

        config.listen_port = 23456;
        service
            .persist_ephemeral_listen_port_if_needed(&config, 34567)
            .await
            .unwrap();
        assert_eq!(
            db.get_global_proxy_config().await.unwrap().listen_port,
            23456
        );
        assert_app_proxy_configs_unchanged(&db, &configs).await;
    }

    #[tokio::test]
    async fn update_global_config_preserves_app_proxy_configs() {
        let db = Arc::new(Database::memory().unwrap());
        let configs = seed_distinct_app_proxy_configs(&db).await;
        let service = ProxyService::new(db.clone());
        let mut global = db.get_global_proxy_config().await.unwrap();
        global.enable_logging = !global.enable_logging;
        global.listen_port = 23456;

        let restarted = service.update_global_config(&global).await.unwrap();

        assert!(!restarted, "服务没在跑，不该报重启");
        assert_app_proxy_configs_unchanged(&db, &configs).await;
        assert_eq!(
            serde_json::to_value(db.get_global_proxy_config().await.unwrap()).unwrap(),
            serde_json::to_value(global).unwrap()
        );
    }

    /// 新端口绑不上时「保存失败」要等于什么都没变：库里还是旧端口、服务还在旧端口上跑。
    /// 服务停着不管的话，下一次保存会因为「没在跑」直接假成功。
    #[tokio::test]
    async fn failed_restart_restores_previous_config_and_server() {
        let db = Arc::new(Database::memory().unwrap());
        let service = ProxyService::new(db.clone());
        let mut global = db.get_global_proxy_config().await.unwrap();
        global.listen_address = "127.0.0.1".to_string();
        global.listen_port = 0;
        db.update_global_proxy_config(global).await.unwrap();
        let running_port = service.start().await.unwrap().port;
        assert_ne!(running_port, 0);

        // 占住另一个端口，让重启时绑定失败
        let blocker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken_port = blocker.local_addr().unwrap().port();
        let mut attempt = db.get_global_proxy_config().await.unwrap();
        attempt.listen_port = taken_port;

        let error = service
            .update_global_config(&attempt)
            .await
            .expect_err("binding a taken port must fail");
        assert!(error.contains("重启代理服务器失败"), "{error}");

        assert_eq!(
            db.get_global_proxy_config().await.unwrap().listen_port,
            running_port,
            "库里应回到原端口"
        );
        let status = service.get_status().await.unwrap();
        assert!(status.running, "服务应按原配置重新拉起");
        assert_eq!(status.port, running_port);

        // 再保存一次不再假成功：服务在跑，配置没变就实时应用
        let again = db.get_global_proxy_config().await.unwrap();
        assert!(!service.update_global_config(&again).await.unwrap());
        assert!(service.is_running().await);
        service.stop().await.unwrap();
        drop(blocker);
    }
}
