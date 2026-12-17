use std::io::Read;
use std::sync::Arc;

use cc_switch_core::database::Database;
use cc_switch_core::services::{configuration_plan, diagnostics, recovery};
use cc_switch_core::{frontend_apps, AppState, AppType};
use serde_json::{json, Value};

mod sessions;

pub fn run(raw: &[String]) -> Option<i32> {
    let mut arguments = raw.to_vec();
    let mut app_name = None;
    let mut option_error = None;
    while let Some(index) = arguments.iter().position(|value| value == "--app") {
        arguments.remove(index);
        if index >= arguments.len() || arguments[index].starts_with("--") {
            option_error = Some("--app 后面要跟应用名".to_string());
            break;
        }
        if app_name.is_some() {
            option_error = Some("--app 不能重复".to_string());
        }
        app_name = Some(arguments.remove(index));
    }
    if let Err(error) = normalize_all_option(&mut arguments) {
        if option_error.is_none() {
            option_error = Some(error);
        }
    }
    let recognized = matches!(
        arguments.first().map(String::as_str),
        Some("doctor" | "backup" | "failover" | "routing" | "models" | "sessions" | "usage")
    ) || arguments.first().map(String::as_str) == Some("config")
        && matches!(
            arguments.get(1).map(String::as_str),
            Some("preview" | "apply" | "recover")
        );
    if !recognized {
        return None;
    }
    let json_output = arguments.iter().any(|argument| argument == "--json");
    arguments.retain(|argument| argument != "--json");
    let result = option_error.map_or_else(|| execute(&arguments, app_name.as_deref()), Err);
    Some(match result {
        Ok((value, code)) => {
            if json_output {
                println!("{}", serde_json::to_string(&value).unwrap());
            } else if let Some(command) = value.get("resumeCommand").and_then(Value::as_str) {
                println!("{command}");
            } else {
                println!("{}", serde_json::to_string_pretty(&value).unwrap());
            }
            code
        }
        Err(message) => {
            let message = cc_switch_core::diagnostic_text(&message);
            if json_output {
                println!(
                    "{}",
                    json!({"schemaVersion":1,"status":"failed","error":{"code":"command.failed","message":message}})
                );
            } else {
                eprintln!("错误：{message}");
            }
            1
        }
    })
}

fn normalize_all_option(arguments: &mut Vec<String>) -> Result<(), String> {
    let positions: Vec<usize> = arguments
        .iter()
        .enumerate()
        .filter_map(|(index, argument)| (argument == "--all").then_some(index))
        .collect();
    if positions.len() > 1 {
        return Err("--all 不能重复".into());
    }
    let Some(index) = positions.first().copied() else {
        return Ok(());
    };
    arguments.remove(index);
    if arguments
        .first()
        .is_some_and(|command| command == "sessions")
    {
        arguments.insert(1, "--all".to_string());
        Ok(())
    } else {
        Err("--all 只能用于 sessions 命令".into())
    }
}

fn select_app(name: Option<&str>) -> Result<AppType, String> {
    let allowed = frontend_apps::load_whitelist("cli");
    let app = match name {
        Some(name) => name.parse::<AppType>().map_err(|error| error.to_string())?,
        None => allowed
            .first()
            .cloned()
            .ok_or("CLI 应用白名单为空，请先配置 frontend-apps.json")?,
    };
    if !allowed.contains(&app) {
        return Err(format!("{} 不在 CLI 应用白名单中", app.as_str()));
    }
    Ok(app)
}

fn read_state() -> Result<AppState, String> {
    Ok(AppState::new(Arc::new(
        Database::open_read_only().map_err(|error| error.to_string())?,
    )))
}

fn write_state() -> Result<Arc<AppState>, String> {
    let state = Arc::new(AppState::new(Arc::new(
        Database::open_existing().map_err(|error| error.to_string())?,
    )));
    state.proxy_service.set_hooks(super::cli_hooks(&state));
    Ok(state)
}

fn serialized(value: impl serde::Serialize, code: i32) -> Result<(Value, i32), String> {
    serde_json::to_value(value)
        .map(|value| (value, code))
        .map_err(|error| error.to_string())
}

fn read_plan<ValueType: serde::de::DeserializeOwned>(path: &str) -> Result<ValueType, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > 1024 * 1024 {
        return Err("计划文件超过 1 MiB".into());
    }
    serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
        .map_err(|_| "计划文件无效，请重新运行 preview".into())
}

fn execute(arguments: &[String], app_name: Option<&str>) -> Result<(Value, i32), String> {
    let args: Vec<_> = arguments.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["sessions", rest @ ..] => sessions::execute(rest, app_name),
        ["usage", "summary", "--range", range] => sessions::summary(&select_app(app_name)?, range),
        ["usage", ..] => Err("用法：usage summary --range today|7d|30d [--json]".into()),
        ["models", "profile", id] => serialized(cc_switch_core::services::model_profiles::inspect(&read_state()?.db, &select_app(app_name)?, id)?, 0),
        ["models", "apply", id, revision] => {
            let state = write_state()?;
            cc_switch_core::services::model_profiles::apply_suggestions(&state, &select_app(app_name)?, id, revision)?;
            serialized(json!({"schemaVersion":1,"status":"succeeded"}), 0)
        }
        ["models", "verify", id, model, "--yes"] => {
            let state = write_state()?;
            cc_switch_core::startup::reload_outbound_http(&state.db)?;
            let result = cc_switch_core::block_on(cc_switch_core::services::model_profiles::verify_text(&state, &select_app(app_name)?, id, model))?;
            let code = if result.success && result.current { 0 } else { 2 };
            serialized(result, code)
        }
        ["routing", "show"] => serialized(cc_switch_core::services::routing_policy::get(&read_state()?.db, &select_app(app_name)?)?, 0),
        ["routing", "set", path] => {
            let policy = read_plan(path)?;
            cc_switch_core::services::routing_policy::save(&write_state()?.db, &select_app(app_name)?, &policy)?;
            serialized(policy, 0)
        }
        ["failover", "list"] | ["failover", "health"] => {
            let state = read_state()?;
            serialized(cc_switch_core::block_on(cc_switch_core::services::failover::queue::status(&state, &select_app(app_name)?))?, 0)
        }
        ["failover", "add", id] | ["failover", "remove", id] => {
            let state = write_state()?;
            let app = select_app(app_name)?;
            cc_switch_core::block_on(async {
                if args[1] == "add" { cc_switch_core::services::failover::queue::add(&state, app.as_str(), id).await }
                else { cc_switch_core::services::failover::queue::remove(&state, app.as_str(), id).await }
            })?;
            serialized(cc_switch_core::block_on(cc_switch_core::services::failover::queue::status(&state, &app))?, 0)
        }
        ["failover", "enable"] | ["failover", "disable"] => {
            let state = write_state()?;
            let app = select_app(app_name)?;
            cc_switch_core::block_on(cc_switch_core::services::failover::queue::set_enabled(&state, app.as_str(), args[1] == "enable", |_| {}))?;
            serialized(cc_switch_core::block_on(cc_switch_core::services::failover::queue::status(&state, &app))?, 0)
        }
        ["failover", "reorder", ids @ ..] => {
            let state = write_state()?;
            let app = select_app(app_name)?;
            let ids = ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
            cc_switch_core::block_on(cc_switch_core::services::failover::queue::reorder(&state, &app, &ids))?;
            serialized(cc_switch_core::block_on(cc_switch_core::services::failover::queue::status(&state, &app))?, 0)
        }
        ["doctor"] | ["doctor", "--redacted"] => {
            let app = select_app(app_name)?;
            let state = read_state().ok();
            let report = diagnostics::inspect(state.as_ref(), &app);
            let code = if report.has_errors() { 2 } else { 0 };
            serialized(if args.contains(&"--redacted") { report.redacted() } else { report }, code)
        }
        ["backup", "list"] => serialized(json!({"schemaVersion":1,"backups":Database::list_backups().map_err(|error| error.to_string())?}), 0),
        ["backup", "create"] => {
            let _control = super::lock_proxy_control(&super::app_dir().join("cli-control.lock"))?;
            let state = write_state()?;
            let path = state.db.backup_database_file().map_err(|error| error.to_string())?.ok_or("数据库不存在，未创建备份")?;
            serialized(json!({"schemaVersion":1,"filename":path.file_name().unwrap_or_default().to_string_lossy()}), 0)
        }
        ["backup", "preview", filename] => serialized(recovery::preview(&read_state()?, filename)?, 0),
        ["backup", "restore", "--plan", path, "--yes"] => {
            let plan: recovery::RestorePlan = read_plan(path)?;
            let _control = super::lock_proxy_control(&super::app_dir().join("cli-control.lock"))?;
            let state = write_state()?;
            let report = recovery::restore(&state, &plan);
            let code = if report.succeeded() { 0 } else { 1 };
            serialized(report, code)
        }
        ["config", "preview", "provider", provider] => {
            let app = select_app(app_name)?;
            serialized(configuration_plan::preview(&read_state()?, configuration_plan::ConfigurationAction::Provider { app, provider_id: (*provider).into() })?, 0)
        }
        ["config", "preview", "mode", mode] | ["config", "preview", "mode", mode, _] => {
            let app = select_app(app_name)?;
            let target = match *mode {
                "direct" => configuration_plan::TargetMode::Direct,
                "route" => configuration_plan::TargetMode::Route,
                "aggregation" => configuration_plan::TargetMode::Aggregation,
                _ => return Err("模式必须为 direct、route 或 aggregation".into()),
            };
            if target == configuration_plan::TargetMode::Direct && args.len() > 4 { return Err("direct 不接受供应商参数；请分别预览并应用供应商".into()); }
            serialized(configuration_plan::preview(&read_state()?, configuration_plan::ConfigurationAction::Mode { app, target, provider_id: args.get(4).map(|id| (*id).into()) })?, 0)
        }
        ["config", "recover", "--preview"] => {
            let app = select_app(app_name)?;
            serialized(configuration_plan::preview(&read_state()?, configuration_plan::ConfigurationAction::Recover { app })?, 0)
        }
        ["config", "apply", path, "--yes"] => {
            let plan: configuration_plan::ConfigurationPlan = read_plan(path)?;
            let selected = select_app(Some(plan.action.app().as_str()))?;
            if app_name.is_some() && select_app(app_name)? != selected { return Err("--app 与计划的客户端不一致".into()); }
            let _control = super::lock_proxy_control(&super::app_dir().join("cli-control.lock"))?;
            let state = write_state()?;
            let report = cc_switch_core::block_on(configuration_plan::apply(&state, &plan, true));
            let code = if report.succeeded() { 0 } else { 1 };
            serialized(report, code)
        }
        _ => Err("用法：doctor [--redacted]；backup list|create|preview <filename>|restore --plan <file> --yes；config preview mode <direct|route|aggregation> [provider]|provider <id>；config recover --preview；config apply <plan.json> --yes；routing show|set <policy.json>；models profile <id>|apply <id> <revision>|verify <id> <model> --yes；failover list|health|enable|disable|add <id>|remove <id>|reorder <ids...>。可追加 --app <app> 和 --json。".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_all_option;

    #[test]
    fn accepts_documented_global_all_sessions_syntax() {
        let mut args = ["--all", "sessions", "list"]
            .into_iter()
            .map(str::to_string)
            .collect();
        normalize_all_option(&mut args).unwrap();
        assert_eq!(args, ["sessions", "--all", "list"]);
    }

    #[test]
    fn moves_all_after_sessions_when_already_present() {
        let mut args = ["sessions", "sync-usage", "--all"]
            .into_iter()
            .map(str::to_string)
            .collect();
        normalize_all_option(&mut args).unwrap();
        assert_eq!(args, ["sessions", "--all", "sync-usage"]);
    }

    #[test]
    fn rejects_all_for_non_session_commands() {
        let mut args = ["--all", "doctor"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(normalize_all_option(&mut args).is_err());
    }

    #[test]
    fn rejects_duplicate_all_option() {
        let mut args = ["--all", "sessions", "list", "--all"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(
            normalize_all_option(&mut args).unwrap_err(),
            "--all 不能重复"
        );
    }
}
