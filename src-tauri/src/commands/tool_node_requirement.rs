use super::*;

/// 新版本要求的 Node 和升级会用到的 Node 对不上。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NodeRequirementGap {
    /// 目标版本的 `engines.node`，原样展示。
    required: String,
    /// 升级会用到的 node 的版本（不带 `v`）。
    current: String,
}

/// 升级到 `target` 会不会被 Node 版本挡住。只看 npm 包、且默认那处由 node 运行的安装。
pub(super) async fn update_node_gap(
    client: &reqwest::Client,
    tool: &str,
    target: &str,
) -> Option<NodeRequirementGap> {
    let package = npm_package_for_version(tool, Some(target))?.name;

    #[cfg(target_os = "windows")]
    if wsl_distro_for_tool(tool).is_some() {
        return None;
    }
    let owned = tool.to_string();
    let current = tokio::task::spawn_blocking(move || update_node_version(&owned))
        .await
        .ok()??;
    let required = fetch_engines_node(client, package, target).await?;
    match node_range_satisfied(&required, &current) {
        Some(false) => Some(NodeRequirementGap { required, current }),
        _ => None,
    }
}

/// 执行升级前的检查：目标是 `latest`（`npm i -g <pkg>@latest` 与各家 self-update 的稳定通道）。
pub(super) async fn ensure_update_node(tool: &str) -> Result<(), String> {
    // Only OpenCode uses its installed major version to choose between npm packages.
    // Do not launch a CLI (or a WSL login shell) for a fixed package or a non-npm tool.
    let local = if tool == "opencode" {
        tokio::task::spawn_blocking(|| local_tool_version("opencode"))
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let Some(package) = npm_package_for_version(tool, local.as_deref()).map(|pkg| pkg.name) else {
        return Ok(());
    };
    let client = crate::proxy::http_client::get();
    let Some(latest) = fetch_npm_dist_tags(&client, package)
        .await
        .and_then(|tags| tags.get("latest")?.as_str().map(str::to_string))
    else {
        return Ok(());
    };
    match update_node_gap(&client, tool, &latest).await {
        Some(gap) => {
            let name = tool_display_name(tool);
            Err(format!(
                "{name} {latest} requires Node {}, but this installation runs on Node {}. Upgrade Node first, then update {name}.",
                gap.required, gap.current
            ))
        }
        None => Ok(()),
    }
}

/// 升级默认那处时用到的 node 版本：与锚定升级同源，先找安装旁边的 node，再按 PATH 找。
/// 默认那处不由 node 运行（原生二进制、Homebrew 管、bun）时返回 None。
fn update_node_version(tool: &str) -> Option<String> {
    // Only the default launcher matters here. Diagnostics still enumerate and probe
    // every installation, but a Node check must not run all of their --version commands.
    let deadline = CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT));
    let launcher = locate_default_tool(tool, deadline).ok()?;
    let real = std::fs::canonicalize(&launcher).unwrap_or_else(|_| launcher.clone());
    let (launcher, real) = resolve_mise_shim_install(tool, launcher, real, &mut None, deadline);
    update_node_version_for_install(&launcher, &real)
}

fn update_node_version_for_install(launcher: &Path, real: &Path) -> Option<String> {
    let source = infer_install_source_for_install(launcher, real);
    let real_text = real.to_string_lossy();
    if !real_text.replace('\\', "/").contains("/node_modules/") || source == "bun" {
        return None;
    }
    #[cfg(not(target_os = "windows"))]
    if is_brew_managed_path(&real_text) {
        return None;
    }

    let sibling = launcher
        .parent()
        .map(|dir| {
            dir.join(if cfg!(target_os = "windows") {
                "node.exe"
            } else {
                "node"
            })
        })
        .filter(|node| node.is_file());
    let node = match sibling {
        Some(node) => node,
        None => resolve_path_default(
            "node",
            CommandDeadline::from_timeout(Some(INSTALL_PROBE_TIMEOUT)),
        )
        .ok()
        .flatten()?,
    };
    let dir = node.parent()?;
    #[cfg(not(target_os = "windows"))]
    let path = prepend_search_dir_to_path(dir, &effective_path_os().unwrap_or_default());
    #[cfg(target_os = "windows")]
    let path = format!("{};{}", dir.display(), effective_path_string());
    let output = run_probe_version_command(&node, &path).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = decode_command_output(&output.stdout);
    VERSION_RE.find(&text).map(|m| m.as_str().to_string())
}

/// 读 `<package>@<version>` 的 `engines.node`。单个版本的元数据，不是整份 packument。
async fn fetch_engines_node(
    client: &reqwest::Client,
    package: &str,
    version: &str,
) -> Option<String> {
    let url = format!(
        "https://registry.npmjs.org/{}/{version}",
        package.replace('/', "%2f")
    );
    let json: serde_json::Value = fetch_version_json(client, &url).await?;
    let range = json.get("engines")?.get("node")?.as_str()?.trim();
    (!range.is_empty()).then(|| range.to_string())
}

type Core = [u64; 3];

#[derive(Debug, Clone, Copy)]
enum Bound {
    Ge(Core),
    Gt(Core),
    Le(Core),
    Lt(Core),
}

impl Bound {
    fn admits(self, v: Core) -> bool {
        match self {
            Bound::Ge(b) => v >= b,
            Bound::Gt(b) => v > b,
            Bound::Le(b) => v <= b,
            Bound::Lt(b) => v < b,
        }
    }
}

/// `version` 是否满足 npm 版本范围 `range`。支持比较符、`^`、`~`、x 通配、`a - b` 与 `||`；
/// 认不出的写法返回 None，调用方按「不确定」放行。
fn node_range_satisfied(range: &str, version: &str) -> Option<bool> {
    let (version, _) = parse_semver(version.trim().trim_start_matches('v'))?;
    let mut unknown = false;
    for set in range.split("||") {
        match comparator_set_admits(set, version) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => unknown = true,
        }
    }
    (!unknown).then_some(false)
}

fn comparator_set_admits(set: &str, version: Core) -> Option<bool> {
    let tokens: Vec<&str> = set.split_whitespace().collect();
    let mut bounds = Vec::new();
    if let [low, "-", high] = tokens.as_slice() {
        bounds.extend(comparator(">=", &parse_partial(low)?)?);
        bounds.extend(comparator("<=", &parse_partial(high)?)?);
    } else {
        // `>= 24` 这种比较符与版本之间带空格的写法也合法。
        let mut pending: Option<&str> = None;
        for token in tokens {
            let (op, rest) = split_operator(token);
            let op = match pending.take() {
                Some(_) if !op.is_empty() => return None,
                Some(pending) => pending,
                None => op,
            };
            if rest.is_empty() {
                pending = Some(op);
                continue;
            }
            bounds.extend(comparator(op, &parse_partial(rest)?)?);
        }
        if pending.is_some() {
            return None;
        }
    }
    Some(bounds.into_iter().all(|bound| bound.admits(version)))
}

fn split_operator(token: &str) -> (&str, &str) {
    for op in [">=", "<=", ">", "<", "=", "^", "~"] {
        if let Some(rest) = token.strip_prefix(op) {
            return (op, rest);
        }
    }
    ("", token)
}

/// `24` / `24.16` / `24.16.0` / `24.x` / `*` → 写出来的那几段；`v` 前缀与预发布段忽略。
fn parse_partial(raw: &str) -> Option<Vec<u64>> {
    let core = raw.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = Vec::new();
    for segment in core.split('.') {
        if matches!(segment, "x" | "X" | "*") {
            break;
        }
        parts.push(segment.parse().ok()?);
    }
    (parts.len() <= 3).then_some(parts)
}

fn comparator(op: &str, parts: &[u64]) -> Option<Vec<Bound>> {
    let at = |i: usize| parts.get(i).copied().unwrap_or(0);
    let floor = [at(0), at(1), at(2)];
    // 最后写出的那段 +1、其后归零：`24` → 25.0.0，`24.16` → 24.17.0。
    let next = || {
        let mut core = floor;
        core[parts.len() - 1] += 1;
        for slot in core.iter_mut().skip(parts.len()) {
            *slot = 0;
        }
        core
    };
    let exact = parts.len() == 3;
    if parts.is_empty() {
        return matches!(op, "" | "=" | ">=" | "<=" | "^" | "~").then(Vec::new);
    }
    Some(match op {
        "" | "=" if exact => vec![Bound::Ge(floor), Bound::Le(floor)],
        "" | "=" => vec![Bound::Ge(floor), Bound::Lt(next())],
        ">=" => vec![Bound::Ge(floor)],
        ">" if exact => vec![Bound::Gt(floor)],
        ">" => vec![Bound::Ge(next())],
        "<" => vec![Bound::Lt(floor)],
        "<=" if exact => vec![Bound::Le(floor)],
        "<=" => vec![Bound::Lt(next())],
        "~" if parts.len() == 1 => vec![Bound::Ge(floor), Bound::Lt([at(0) + 1, 0, 0])],
        "~" => vec![Bound::Ge(floor), Bound::Lt([at(0), at(1) + 1, 0])],
        "^" => {
            let upper = if at(0) > 0 || parts.len() == 1 {
                [at(0) + 1, 0, 0]
            } else if at(1) > 0 || parts.len() == 2 {
                [0, at(1) + 1, 0]
            } else {
                [0, 0, at(2) + 1]
            };
            vec![Bound::Ge(floor), Bound::Lt(upper)]
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn node_check_uses_sibling_node_without_running_the_tool() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join(".nvm/versions/node/v22/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let launcher = bin.join("codex");
        // If the tool is accidentally executed, it creates a visible sentinel.
        std::fs::write(&launcher, "#!/bin/sh\ntouch \"$0.ran\"\nexit 1\n").unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
        let node = bin.join("node");
        std::fs::write(&node, "#!/bin/sh\nprintf 'v22.16.0\\n'\n").unwrap();
        std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o700)).unwrap();
        let real = dir
            .path()
            .join("lib/node_modules/@openai/codex/bin/codex.js");
        assert_eq!(
            update_node_version_for_install(&launcher, &real).as_deref(),
            Some("22.16.0")
        );
        assert!(!bin.join("codex.ran").exists());
        assert!(
            update_node_version_for_install(&launcher, &dir.path().join("native/codex")).is_none()
        );
    }

    #[test]
    fn common_engine_ranges() {
        assert_eq!(node_range_satisfied(">=20", "20.0.0"), Some(true));
        assert_eq!(node_range_satisfied(">=20", "18.20.8"), Some(false));
        assert_eq!(node_range_satisfied(">= 22.0.0", "22.1.0"), Some(true));
        assert_eq!(
            node_range_satisfied("^20.19.0 || >=22.12.0", "21.0.0"),
            Some(false)
        );
        assert_eq!(
            node_range_satisfied("^20.19.0 || >=22.12.0", "20.19.4"),
            Some(true)
        );
        assert_eq!(node_range_satisfied("~18.17", "18.18.0"), Some(false));
        assert_eq!(node_range_satisfied("18.x", "18.20.8"), Some(true));
        assert_eq!(node_range_satisfied("18 - 20", "20.9.0"), Some(true));
        assert_eq!(node_range_satisfied("18 - 20", "21.0.0"), Some(false));
        assert_eq!(node_range_satisfied(">18", "18.9.0"), Some(false));
        assert_eq!(node_range_satisfied("<=20", "20.9.0"), Some(true));
        assert_eq!(node_range_satisfied("*", "4.0.0"), Some(true));
        assert_eq!(node_range_satisfied("^0.2.3", "0.3.0"), Some(false));
    }

    #[test]
    fn unknown_syntax_never_blocks() {
        assert_eq!(node_range_satisfied("node >= 20", "18.0.0"), None);
        assert_eq!(node_range_satisfied(">=", "18.0.0"), None);
        // 一侧认不出、另一侧满足时仍算满足。
        assert_eq!(node_range_satisfied("lts/* || >=18", "20.0.0"), Some(true));
        assert_eq!(node_range_satisfied(">=20", "not-a-version"), None);
    }
}
