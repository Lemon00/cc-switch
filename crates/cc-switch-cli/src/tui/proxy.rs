use cc_switch_core::proxy::http_client;
use cc_switch_core::proxy_config::{AppProxyConfig, GlobalProxyConfig};
use cc_switch_core::{AppState, AppType};

use super::form::{Field, Form, Kind};

pub(super) fn listener(state: &AppState) -> Result<Form, String> {
    let config =
        cc_switch_core::block_on(state.db.get_global_proxy_config()).map_err(|e| e.to_string())?;
    Ok(Form::new(
        "全局监听地址与端口（停止本地路由后保存）",
        vec![
            Field::text("监听 IP 地址", &config.listen_address),
            Field::text("监听端口（1–65535）", config.listen_port.to_string()),
        ],
        Kind::Listener(config),
    ))
}

pub(super) fn parameters(state: &AppState, app: &AppType) -> Result<Form, String> {
    let config = cc_switch_core::block_on(state.db.get_proxy_config_for_app(app))
        .map_err(|e| e.to_string())?;
    Ok(Form::new(
        &format!("{} 请求参数（重启本地路由后生效）", app.as_str()),
        vec![
            Field::text("最大重试次数（0–10）", config.max_retries.to_string()),
            Field::text(
                "流式首字超时（秒，1–120）",
                config.streaming_first_byte_timeout.to_string(),
            ),
            Field::text(
                "流式静默超时（秒，0 禁用 / 60–600）",
                config.streaming_idle_timeout.to_string(),
            ),
            Field::text(
                "非流式总超时（秒，60–1200）",
                config.non_streaming_timeout.to_string(),
            ),
        ],
        Kind::ProxyParameters(config),
    ))
}

pub(super) fn outbound(state: &AppState) -> Result<Form, String> {
    let url = state.db.get_global_proxy_url().map_err(|e| e.to_string())?;
    let mut field = Field::text(
        "出站代理 URL（留空清除；F2 显示）",
        url.as_deref().unwrap_or_default(),
    );
    field.secret = true;
    Ok(Form::new(
        "全局出站代理 · HTTP / HTTPS / SOCKS5 / SOCKS5H",
        vec![field],
        Kind::Outbound(url),
    ))
}

fn number(form: &Form, index: usize, min: u32, max: u32) -> Result<u32, String> {
    let value = form.fields[index]
        .value
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{}：请输入整数", form.fields[index].label))?;
    if !(min..=max).contains(&value) {
        return Err(format!(
            "{}：允许范围 {min}–{max}",
            form.fields[index].label
        ));
    }
    Ok(value)
}

fn merge<T: PartialEq + Clone>(current: &mut T, original: &T, next: &T) -> Result<(), String> {
    if next == original {
        return Ok(());
    }
    if current != original && current != next {
        return Err("此字段已被其他窗口修改，请取消草稿、刷新后重新编辑".into());
    }
    *current = next.clone();
    Ok(())
}

pub(super) fn listener_value(
    form: &Form,
    mut current: GlobalProxyConfig,
) -> Result<GlobalProxyConfig, String> {
    let Kind::Listener(original) = &form.kind else {
        return Err("不是监听配置".into());
    };
    let address = form.fields[0]
        .value
        .trim()
        .parse::<std::net::IpAddr>()
        .map_err(|_| "监听地址必须是 IPv4 或 IPv6 地址，例如 127.0.0.1 或 ::1")?
        .to_string();
    let port = number(form, 1, 1, 65535)? as u16;
    merge(
        &mut current.listen_address,
        &original.listen_address,
        &address,
    )?;
    merge(&mut current.listen_port, &original.listen_port, &port)?;
    Ok(current)
}

pub(super) fn parameter_value(
    form: &Form,
    mut current: AppProxyConfig,
) -> Result<AppProxyConfig, String> {
    let Kind::ProxyParameters(original) = &form.kind else {
        return Err("不是请求参数".into());
    };
    let retries = number(form, 0, 0, 10)?;
    let first = number(form, 1, 1, 120)?;
    let idle = number(form, 2, 0, 600)?;
    if idle != 0 && idle < 60 {
        return Err("静默超时应为 0（禁用）或 60–600 秒".into());
    }
    let total = number(form, 3, 60, 1200)?;
    merge(&mut current.max_retries, &original.max_retries, &retries)?;
    merge(
        &mut current.streaming_first_byte_timeout,
        &original.streaming_first_byte_timeout,
        &first,
    )?;
    merge(
        &mut current.streaming_idle_timeout,
        &original.streaming_idle_timeout,
        &idle,
    )?;
    merge(
        &mut current.non_streaming_timeout,
        &original.non_streaming_timeout,
        &total,
    )?;
    Ok(current)
}

pub(super) fn save(form: &Form, state: &AppState) -> Result<String, String> {
    let _guard =
        super::super::lock_proxy_control(&super::super::app_dir().join("cli-control.lock"))?;
    match &form.kind {
        Kind::RoutingPolicy(app, original) => {
            use cc_switch_core::services::routing_policy::{self, Strategy};
            let current = routing_policy::get(&state.db, app)?;
            if current != original.policy {
                return Err("策略已被修改，请刷新后重试".into());
            }
            let mut next = current;
            next.strategy = match form.fields[0].value.trim() {
                "round_robin" => Strategy::RoundRobin,
                "priority" => Strategy::Priority,
                _ => return Err("策略必须为 round_robin 或 priority".into()),
            };
            next.session_affinity = form.fields[1].value == "true";
            next.priority = form.fields[2]
                .value
                .split_whitespace()
                .map(str::to_string)
                .collect();
            routing_policy::save_checked(&state.db, app, &next, &original.revision)?;
            Ok("聚合策略已保存，下次请求生效".into())
        }
        Kind::FailoverOrder(app) => {
            let ids = form.fields[0]
                .value
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>();
            cc_switch_core::block_on(cc_switch_core::services::failover::queue::reorder(
                state, app, &ids,
            ))?;
            Ok("故障转移队列顺序已保存".into())
        }
        Kind::Listener(_) => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let current = rt
                .block_on(state.db.get_global_proxy_config())
                .map_err(|e| e.to_string())?;
            let next = listener_value(form, current)?;
            if !form.dirty() {
                return Ok("监听配置未更改".into());
            }
            if super::super::running_proxy_pid().is_some()
                || super::super::proxy_port_in_use(&rt, state)
            {
                return Err("请先停止代理再修改监听地址：Esc 返回后按 x 停止 CLI 代理；桌面端代理请在桌面端停止。草稿已保留".into());
            }
            for app in cc_switch_core::mode::controller::PROXY_APPS {
                if cc_switch_core::mode::current::mode_state(&app)
                    .map_err(|error| error.to_string())?
                    .attached
                {
                    return Err(format!(
                        "{} 客户端仍连接代理，请先停止并分离客户端，再保存监听地址",
                        app.as_str()
                    ));
                }
            }
            // The daemon owns the listener. Never start an in-process TUI server.
            rt.block_on(state.proxy_service.update_global_config(&next))?;
            Ok("监听配置已保存；返回本地路由页按 s 启动服务".into())
        }
        Kind::ProxyParameters(original) => {
            let app = original
                .app_type
                .parse::<AppType>()
                .map_err(|e| e.to_string())?;
            let current = cc_switch_core::block_on(state.db.get_proxy_config_for_app(&app))
                .map_err(|e| e.to_string())?;
            let next = parameter_value(form, current)?;
            cc_switch_core::block_on(cc_switch_core::services::ProxyService::save_app_parameters(
                state, next,
            ))?;
            Ok("当前应用请求参数已保存；已运行的后台代理需停止并重新启动".into())
        }
        Kind::Outbound(original) => {
            let text = form.fields[0].value.trim();
            let next = (!text.is_empty()).then(|| text.to_owned());
            http_client::validate_proxy(next.as_deref())?;
            let previous = state.db.get_global_proxy_url().map_err(|e| e.to_string())?;
            let mut merged = previous.clone();
            merge(&mut merged, original, &next)?;
            state
                .db
                .set_global_proxy_url(merged.as_deref())
                .map_err(|e| e.to_string())?;
            if let Err(error) = http_client::apply_proxy(merged.as_deref()) {
                state
                    .db
                    .set_global_proxy_url(previous.as_deref())
                    .map_err(|restore| format!("{error}；恢复出站配置失败：{restore}"))?;
                return Err(error);
            }
            Ok("全局出站代理已保存；已运行的 CLI / 桌面端代理需重启后生效".into())
        }
        _ => Err("不是代理配置".into()),
    }
}

pub(super) fn mode_label(mode: &str) -> &'static str {
    match mode {
        "stack" => "聚合",
        "route" => "路由",
        _ => "直连",
    }
}

pub(super) fn notice_text(notice: &str) -> &'static str {
    match notice {
        "routeOwnsCatalog" => "当前供应商指定了其他模型目录；按 c 改用聚合模型目录",
        "officialModelsBundled" => "官方模型列表暂不可用，当前使用内置列表",
        "officialModelsUnavailable" => "官方模型列表不可用，聚合模型暂时无法发布",
        "officialModelsOutdated" => "本机 Codex 版本过旧，请更新后刷新",
        _ => "模型目录有提示，请刷新后检查客户端模型列表",
    }
}
