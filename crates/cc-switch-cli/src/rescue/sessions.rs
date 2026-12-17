use cc_switch_core::database::{usage::usage_range_start, Database};
use cc_switch_core::services::session_usage;
use cc_switch_core::session_manager::{self, cache, content, SessionMeta};
use cc_switch_core::{frontend_apps, settings, AppType};
use serde_json::{json, Value};

const USAGE: &str = "用法：sessions list | search <关键词> | show <ID> | resume <ID> --print | sync-usage；可指定 --app <应用> 或 --all";

pub(super) fn summary(app: &AppType, range: &str) -> Result<(Value, i32), String> {
    let start = Some(usage_range_start(range)?);
    let db = Database::open_read_only().map_err(|e| e.to_string())?;
    let filter = Some(app.as_str());
    let summary = db
        .get_usage_summary(start, None, filter, None, None)
        .map_err(|e| e.to_string())?;
    let models = db
        .get_model_stats(start, None, filter, None, None)
        .map_err(|e| e.to_string())?;
    let providers = db
        .get_provider_stats(start, None, filter, None, None)
        .map_err(|e| e.to_string())?;
    Ok((
        json!({"schemaVersion":1,"app":app.as_str(),"range":range,"start":start,
        "summary":summary,"models":models,"providers":providers}),
        0,
    ))
}

fn sync(apps: &[AppType]) -> Result<(Value, i32), String> {
    let db = Database::open_existing().map_err(|e| e.to_string())?;
    let mut result = session_usage::sync_selected(&db, apps);
    let (status, code) = if !result.errors.is_empty() {
        if result.imported > 0 || result.skipped > 0 {
            ("partial", 2)
        } else {
            ("failed", 1)
        }
    } else if result.deferred_files > 0 {
        ("partial", 2)
    } else if result.imported == 0 {
        ("skipped", 0)
    } else {
        ("succeeded", 0)
    };
    for error in &mut result.errors {
        *error = cc_switch_core::diagnostic_text(error);
    }
    let mut report = serde_json::to_value(&result).map_err(|e| e.to_string())?;
    report["schemaVersion"] = json!(1);
    report["apps"] = json!(apps);
    report["status"] = json!(status);
    report["failed"] = json!(result.errors.len());
    Ok((report, code))
}

fn fingerprint(meta: &SessionMeta) -> Result<cache::Fingerprint, String> {
    let source = content::validate_source(
        &meta.provider_id,
        meta.source_path.as_deref().ok_or("会话没有可读取的来源")?,
    )?;
    cache::source_fingerprint(&source).map_err(|e| e.to_string())
}

fn matches_query(meta: &SessionMeta, query: &str) -> bool {
    [
        Some(&meta.session_id),
        meta.title.as_ref(),
        meta.summary.as_ref(),
        meta.project_dir.as_ref(),
    ]
    .into_iter()
    .flatten()
    .any(|value| value.to_lowercase().contains(query))
}

pub(super) fn execute(args: &[&str], app_name: Option<&str>) -> Result<(Value, i32), String> {
    let mut args = args.to_vec();
    let apps = if let Some(i) = args.iter().position(|a| *a == "--all") {
        if app_name.is_some() {
            return Err("--all 和 --app 不能同时指定".into());
        }
        args.remove(i);
        frontend_apps::load_whitelist("cli")
    } else {
        vec![super::select_app(app_name)?]
    };
    if apps.is_empty() {
        return Err("CLI 应用白名单为空".into());
    }
    settings::refresh_settings_read_only().map_err(|e| e.to_string())?;
    if args == ["sync-usage"] {
        return sync(&apps);
    }
    let (cmd, rest) = args.split_first().ok_or(USAGE)?;
    let (needle, options) = match (*cmd, rest) {
        ("list", options) => ("", options),
        ("show" | "resume" | "search", [value, options @ ..])
            if !value.trim().is_empty() && !value.starts_with("--") =>
        {
            (*value, options)
        }
        _ => return Err(USAGE.into()),
    };
    let single = matches!(*cmd, "show" | "resume");
    let mut source = None;
    let mut print = false;
    let mut limit = None;
    let mut offset = None;
    let mut opts = options.iter().copied();
    while let Some(option) = opts.next() {
        match option {
            "--print" if *cmd == "resume" && !print => print = true,
            "--source" if single && source.is_none() => source = Some(opts.next().ok_or(USAGE)?),
            "--limit" if *cmd != "resume" && limit.is_none() => {
                limit = Some(
                    opts.next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|v| (1..=100).contains(v))
                        .ok_or("--limit 应为 1 至 100")?,
                )
            }
            "--offset" if *cmd != "resume" && offset.is_none() => {
                offset = Some(
                    opts.next()
                        .and_then(|v| v.parse::<usize>().ok())
                        .ok_or("--offset 应为非负整数")?,
                )
            }
            _ => return Err(USAGE.into()),
        }
    }
    if *cmd == "resume" && !print {
        return Err("仅支持 resume <ID> --print，不会执行命令".into());
    }
    let (limit, offset) = (limit.unwrap_or(20), offset.unwrap_or(0));
    let mut rows = Vec::new();
    let mut warnings = Vec::new();
    let query = needle.to_lowercase();
    for app in apps {
        let scan = session_manager::scan_provider(app.as_str())?;
        if let Some(warning) = scan.warning {
            warnings.push(cc_switch_core::diagnostic_text(&warning));
        }
        rows.extend(scan.sessions.into_iter().filter(|m| match *cmd {
            "list" => true,
            "search" => matches_query(m, &query),
            _ => {
                m.session_id == needle && source.is_none_or(|s| m.source_path.as_deref() == Some(s))
            }
        }));
    }
    if !single {
        rows.sort_by(|a, b| {
            b.last_active_at
                .or(b.created_at)
                .cmp(&a.last_active_at.or(a.created_at))
                .then_with(|| {
                    (&a.provider_id, &a.session_id, &a.source_path).cmp(&(
                        &b.provider_id,
                        &b.session_id,
                        &b.source_path,
                    ))
                })
        });
        let total = rows.len();
        let sessions = rows
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|mut row| {
                row.resume_command = None;
                row
            })
            .collect::<Vec<_>>();
        return Ok((
            json!({"schemaVersion":1,"sessions":sessions,"total":total,"limit":limit,"offset":offset,"warnings":warnings}),
            0,
        ));
    }
    let row = match rows.as_slice() {
        [] => return Err("未找到指定会话或来源".into()),
        [row] => row,
        _ => {
            return Err(
                "会话 ID 对应多个来源，请从 sessions list 复制 sourcePath 并指定 --source".into(),
            )
        }
    };
    let before = fingerprint(row)?;
    if print {
        let command = row.resume_command.as_deref().ok_or("该会话不支持恢复")?;
        return Ok((json!({"schemaVersion":1,"resumeCommand":command}), 0));
    }
    let loaded = session_manager::load_transcript(
        &row.provider_id,
        row.source_path.as_deref().ok_or("会话缺少来源")?,
    )?;
    if before != fingerprint(row)? {
        return Err("会话在读取期间发生变化，请重试".into());
    }
    let all = &loaded.transcript.messages;
    let messages = all
        .iter()
        .skip(offset)
        .take(limit)
        .map(|m| {
            let text: String = m.content.chars().take(4096).collect();
            json!({"role":m.role,"ts":m.ts,"content":text,"truncated":text.len() < m.content.len()})
        })
        .collect::<Vec<_>>();
    Ok((
        json!({"schemaVersion":1,"sessionId":needle,"providerId":row.provider_id,"sourcePath":row.source_path,
        "messages":messages,"total":all.len(),"offset":offset,"limit":limit,"warnings":warnings}),
        0,
    ))
}
