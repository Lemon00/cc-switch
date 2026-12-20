# 配置诊断、预览与恢复

适用范围：阶段 A 新增的本地诊断、模式/供应商配置计划，以及数据库备份恢复。GUI、CLI、TUI 调用同一核心服务。诊断不向供应商发送请求。

## 桌面入口

应用页右上角「⋯ → 配置诊断与预览」按客户端、配置、路由、供应商、模型展示检查结果。首次使用可按引导检查安装目录、添加供应商，再选择目标供应商并预览应用。Claude、Codex、DSH 还可预览直连、路由、聚合模式。OpenCode 应用所选供应商条目；Antigravity 供应商只用于独立终端启动，不提供全局应用操作。

预览显示实际目录下可能受影响的文件、受管字段范围和操作后果，不展示密钥值。确认时重新核对文件、设备状态、供应商和代理设置摘要；不匹配则拒绝提交，必须重新预览。结果列出文件是否变化、提交后状态核验及未完成操作。此预览入口与原有供应商快捷切换并存；原有快捷入口继续使用原来的确认流程。

已保存路由/聚合模式但客户端尚未接入时，应用供应商只记住路由目标，不改写当前客户端文件。预览会说明此行为，结果为 `deferred`，相关步骤为 `remembered`；还需预览并应用路由/聚合模式才能接入。切换为直连后也可重新预览并应用供应商。

OpenCode 的 OMO/OMO Slim 包含额外的插件和 Agent 文件，本阶段普通供应商预览会明确拒绝这两类配置，请使用原有 OMO 管理入口。

「设置 → 数据 → 数据库备份 → 恢复」先验证选中的 SQLite 备份、展示供应商/MCP/提示词数量和覆盖范围，再提交恢复。源备份内容或当前配置在预览后变化时需要重试。恢复前生成一致性安全备份，并保留源备份。数据库恢复完成、客户端配置同步失败时显示“部分完成”，不能当成数据库未恢复。

恢复后界面取消旧查询并重新读取。运行中的桌面主窗口也会在获得焦点及每 5 秒检查 CLI 恢复代次，重载设置、出站代理和查询缓存。数据库替换和客户端文件同步不是跨进程原子事务；恢复时应暂停其他进程的配置写入。

运行中的本地代理会在处理下一条 HTTP 请求前检查恢复代次，并在其自身进程中重载出站代理连接池。重载失败返回 HTTP 503（`restored_configuration_unavailable`），修正配置后下一条请求会重试；不会把失败代次标记为已处理。恢复前已经开始的请求不属于这次切换保证。

## 诊断含义与隐私

- `client.not_found`：当前宿主 PATH 与常用目录没有启动入口，不能据此断言其他 shell 或其他路径下也未安装。只读诊断不执行客户端，版本显示未验证；在「应用」页主动检测版本。
- `config.path_invalid`、`config.invalid`、`config.unreadable`：路径、语法或访问失败。`config.environment_override` 只列可能影响客户端的变量名，不展示值。
- `config.mode_mismatch`：原生配置中的路由接入字段与保存的状态不一致；预览后重新应用模式。尚不逐项比较所有客户端自有字段。
- `route.port_occupied`：端口不可绑定，且没有验证为 CC Switch 状态接口。`route.stopped` 表示当前模式需要的服务未运行。
- `provider.reference_missing`、`operation.pending`：供应商引用失效或存在未完成操作。诊断不会清理引用、重命名损坏状态或自动补写文件。
- `catalog.reload_unverified`：展示 Codex 目录/登录代次，未确认运行中的客户端已经重读。TUI 托管守护进程需重启，桌面版和插件需彻底退出后重开。
- `network.not_checked`：没有验证连通、鉴权、模型存在性或协议。请主动执行供应商测试；诊断成功不代表模型请求成功，也不把 401 视为成功。

「复制脱敏报告」移除证据中的路径和安装位置，替换配置路径，只保留稳定问题编号、摘要、建议和摘要代次。普通本地报告包含相关配置路径；对外分享时使用脱敏导出。

## CLI 救援

应用命令遵守 `frontend-apps.json` 的 `cli` 白名单，当前可开放范围为 Codex、Antigravity；其余客户端使用 GUI/TUI。备份是全局操作，不受应用白名单限制。诊断与预览不会自动创建或迁移数据库；旧版数据库需先通过相应版本升级。数据库损坏或缺失时诊断仍能报告本地配置问题，数据库恢复计划当前要求可读的现有数据库。

只要 SQLite 可读，当前供应商行的配置 JSON 损坏不会阻止恢复预览。预览对当前数据库的原始内容计算摘要，损坏行在预览后再次变化仍会触发版本冲突；选中的源备份仍须通过完整验证。

PowerShell 示例：

```powershell
cc-switch-cli --app codex doctor --redacted --json
cc-switch-cli backup list --json
cc-switch-cli backup create --json
cc-switch-cli backup preview db_backup_20261207_120000.db --json | Set-Content -Encoding utf8 restore-plan.json
cc-switch-cli backup restore --plan restore-plan.json --yes --json

cc-switch-cli --app codex config preview provider provider-id --json | Set-Content -Encoding utf8 config-plan.json
cc-switch-cli config apply config-plan.json --yes --json
cc-switch-cli --app codex config preview mode direct --json
cc-switch-cli --app codex config recover --preview --json
```

进入路由/聚合前先执行 `proxy enable`，再生成 `config preview mode route|aggregation [provider-id]` 计划。计划文件包含路径和供应商 ID，不含凭据值。`config apply` 根据计划中的应用校验白名单；显式 `--app` 必须一致。CLI 不会因查看帮助或诊断而启动代理。`config recover --preview` 的输出同样交给 `config apply` 提交。

JSON 标准输出只有一个 JSON 值；错误为 `{ "schemaVersion": 1, "status": "failed", "error": { "code": "command.failed", "message": "…" } }`。诊断退出码：`0` 表示没有错误级检查（允许 warning/unknown），`2` 表示发现错误，`1` 表示参数或执行失败。应用/恢复仅完全成功返回 `0`，部分完成、冲突、失败、待恢复及仅记住选择（`deferred`）返回 `1`。不要只检查是否存在输出。

诊断的 `summary`/`evidence`、配置计划的 `fields`/`effects` 和恢复计划的 `effects` 中，可翻译消息采用 `{ "key": "…", "text": "…", "params": {} }`，路径等原始值仍为字符串。桌面按当前语言翻译 `key` 并插入参数，CLI/TUI 可读取 `text`。计划输入仍接受原有字符串消息；跨版本的旧预览可能因配置摘要变化而需要重新生成。

## TUI 与异常中断

TUI「配置与备份」页按 `d` 做本地诊断，`b` 创建备份；上下选择备份，`Enter` 生成恢复预览，`y` 确认，`n`/`Esc` 取消。恢复结果保留在可滚动的查看器中。诊断和预览完成后不触发可能写文件的供应商刷新。

模式和供应商应用沿用设备 `live-state.json` 中的写前操作记录。未开始发布的操作可以丢弃；已经发布的操作补完其余文件与指针；外部改写或缺少暂存内容的文件保留原样并明确列出。现有启动恢复规则仍生效，CLI 的显式恢复用于启动桌面前检查和处理。

数据库备份包含数据库内容，不包含完整客户端目录、会话正文、技能文件或系统钥匙串；设备首写备份位于设备配置目录的 `backups/live-first-write`。恢复失败时保留源备份、安全备份和操作记录；先看结果再决定重试。外部客户端不参与本进程锁，文件检查与发布间仍有乐观并发窗口。

`state.invalid` 表示设备状态文件损坏。请先保存该文件及相邻操作暂存文件，再检查设备配置目录；数据库备份不能修复设备状态，也不能替代原生文件的首写备份。
