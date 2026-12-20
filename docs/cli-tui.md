# CLI 交互管理（TUI）

在交互式终端启动：

```bash
cc-switch-cli tui
cc-switch-cli --app claude tui
cc-switch-cli --app codex tui
cc-switch-cli --app opencode tui
cc-switch-cli --app dsh tui
cc-switch-cli --app agy tui
```

从源码运行：

```bash
cargo run --locked --manifest-path crates/cc-switch-cli/Cargo.toml -- tui
```

TUI 与 CLI、桌面端共用核心服务、配置目录和数据库，遵循 `CC_SWITCH_CONFIG_DIR` 及桌面端自定义目录。TUI 使用 `frontend-apps.json` 的独立 `tui` 白名单，默认开放 Claude、Codex、OpenCode、DeepSeek Harness（`dsh`）、Antigravity（`agy`）。`cli` 白名单仍只控制普通命令，默认 Codex、Antigravity；不会限制 TUI 内部操作。不带命令仍显示 CLI 帮助。

例如 `{"cli":["codex","agy"],"tui":["*"]}`；缺少 `tui` 一项也默认开放五种应用，显式 `"tui":[]` 则禁用 TUI 应用。未指定 `--app` 时选择 TUI 白名单第一项。`[` / `]` 循环切换应用；宽屏显示全部应用，窄屏始终显示当前应用及序号。

## Windows 本地编译（不打包）

在仓库根目录运行 PowerShell 脚本，只编译包含 TUI 的 `cc-switch-cli.exe`，不构建前端、桌面端或安装包，也不会自动启动程序：

```powershell
.\scripts\build-tui-windows.ps1
.\target\windows-gnu\x86_64-pc-windows-gnu\debug\cc-switch-cli.exe tui
```

需要安装 Rust/rustup、`stable-x86_64-pc-windows-gnu` **宿主工具链**及 MinGW 的 GCC、G++、ar、windres。脚本优先查找 PATH，其次检查 `C:\msys64\ucrt64\bin`、`D:\msys64\ucrt64\bin`；缺少工具会报错，不会自动安装。构建结束后恢复原来的工作目录与进程环境变量，不改用户配置。

```powershell
# 优化版本、离线构建或自定义工具路径（均可选）
.\scripts\build-tui-windows.ps1 -Release
.\scripts\build-tui-windows.ps1 -Offline -GnuBin 'D:\msys64\ucrt64\bin'
# 固定 Rust 版本（需先安装对应工具链）
.\scripts\build-tui-windows.ps1 -Toolchain '1.95-x86_64-pc-windows-gnu' -Jobs 2
```

默认 Debug，`-Release` 产物位于同级 `release` 目录；脚本结束时打印完整启动命令。`-Offline` 需要已缓存依赖。默认使用移动的 `stable` 工具链，并打印实际 Rust 版本；需要固定版本时使用 `-Toolchain`。若脚本被执行策略阻止，可用 `powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build-tui-windows.ps1` 仅对本次进程放行。GNU 产物若提示缺少运行库 DLL，将对应 MinGW `bin` 目录加入当前终端的 PATH 后再启动。

## 界面与导航

顶部显示应用和当前供应商，左侧菜单切换模块，内容区显示当前页面的操作。采用低饱和度配色和柔和选中背景，支持 `COLORFGBG` 浅色终端以及 `NO_COLOR`。不依赖 Nerd Font。

供应商列表优先展示名称，ID 放在次行；当前供应商带有 `● 当前` 标记，正在浏览的供应商带有左侧选择条。Codex 供应商页显示使用模式和聚合成员数，聚合模式下各供应商标明「聚合默认」「已加入聚合」「未加入聚合」。内容区足够宽时，右侧展示所选供应商的模型、API 地址、ID 和备注；窄屏且高度足够时改为底部详情，低高度窗口使用紧凑列表。列表底部显示当前可见范围及总数，搜索时显示匹配数量。地址摘要会隐藏 URL 中的账号、密码、查询参数、片段及已知 API Key。

普通 `provider list` 只输出一张「当前 / ID / 名称」表格，模型和地址留给 TUI 详情面板；ID 保持完整以便复制进 `switch` / `launch`。交互终端下按窗口宽度收缩名称列，设置 `NO_COLOR` 后关闭颜色；输出重定向或管道传递时使用同一张表格但不截断名称。`provider current` 仍输出当前 ID。

- `Tab` / `←` / `→` 在菜单与内容间切换；菜单中 `↑↓` 后 `Enter` 打开页面。
- `1`–`9` 直接打开对应模块；`[` / `]` 切换应用。
- `↑↓` / `j k` 选择项目，`Home` / `End` 跳到首尾，`PageUp` / `PageDown` 移动十项。
- `/` 搜索名称或 ID，`Enter` 保留搜索，`Esc` 清除。
- `?` / `F1` 打开当前页面的帮助，支持滚动；`F4` / `!` 查看完整操作结果。
- `q` / `Ctrl+C` 退出。编辑器内字符作为输入，使用 `Esc` 返回。

窗口不足 88 列时菜单与内容分屏显示，仍使用 `Tab` 切换。最小支持 48 列 × 12 行，建议 100 列 × 28 行以上。快捷键放不下时显示 `? 更多`。

## 功能

| 模块 | 操作 |
| --- | --- |
| 首页 | 当前供应商、提示词、MCP / 技能数量、配置位置、代理状态 |
| 供应商 | `a` 新增、`e` 编辑、`c` 复制、`d` 删除、`i` 导入本机配置；`t` 连通性测试、`m` 获取模型列表；`Enter` 切换 Claude / Codex 供应商、同步 OpenCode / DSH 配置或独立启动 Antigravity；Antigravity 下 `u` 确认切换全局配置；OpenCode / Claude / Codex / DSH 下大写 `A` 聚合、`T` 路由、`D` 直连，`g` 聚合成员 |
| MCP | `a` 新增、`Enter` 编辑、空格切换当前应用启用状态、`d` 删除、`i` 导入本机配置 |
| 提示词 | `a` 新增、`Enter` 编辑 Markdown、空格启用 / 停用、`d` 删除、`i` 导入本机提示词 |
| 技能 | `Enter` 查看 SKILL.md、空格启用 / 停用、`f` 发现、`g` 仓库、`a` ZIP 安装、`s` 同步、`u` 更新、`d` 卸载 |
| 技能发现 | 从启用的 GitHub 仓库发现技能、搜索、`Enter` 安装到当前应用 |
| 技能仓库 | 新增 / 编辑仓库及分支、开关发现、删除仓库 |
| 本地路由 | Claude / Codex / OpenCode / DSH / Antigravity 下 `e` 全局监听地址与端口、`p` 当前应用的重试与超时；`s` 启动服务、`x` 停止并分离客户端 |
| 供应商 › 聚合成员 | 空格加入 / 移出、`Enter` 设为默认并进入聚合、`v` 查看模型 ID、`K` / `J` 上移 / 下移、`c` 采用聚合模型目录；`a` 聚合、`t` 路由、`d` 直连；`Esc` 返回供应商页 |
| 用量与日志 | `t` 切换全部、今天、近 7 天、近 30 天；`m` 按模型、`p` 按供应商汇总；`,` / `.` 翻页，每页 50 条，`Enter` 查看详情；`s` 确认后同步当前应用的会话用量 |
| 配置与备份 | `o` 设置全局出站代理地址；`d` 本地诊断；`b` 创建 SQLite 一致性快照备份；上下选择备份，`Enter` 预览恢复，`y` 确认 |
| CLI 设置 | 代理用量记录、后台日志开关；空格切换，`Ctrl+S` 保存 |

删除、切换供应商、启停代理、安装 / 更新远程技能等操作会显示具体对象并要求确认。耗时操作在后台执行，显示进度提示；完成前暂停其他操作，仍可打开帮助。

## 编辑与保存

无桌面救援命令包括 `doctor --json`、`backup list/create/preview`、`backup restore --plan <file> --yes` 和 `config preview/apply`；参数、退出码及恢复边界见[配置救援手册](guides/configuration-rescue-zh.md)。

阶段 B 增加 `routing show/set`、`models profile/apply/verify` 和 `failover list/health/add/remove/reorder/enable/disable`。供应商页 `v` 查看能力档案、`f` 管理队列成员、`h` 查看健康；本地路由页 `f` 查看状态、`F` 启停故障转移、`o` 排序；聚合成员页 `p` 编辑策略。完整参数和边界见[可解释路由手册](guides/explainable-routing-zh.md)。

选择字段后按 `Enter` 编辑。单行按 `Enter`、多行按 `Ctrl+S` 应用到草稿；返回字段列表后再按 `Ctrl+S` 保存整个项目。`Esc` 取消，未保存的修改需确认丢弃。编辑支持方向键、Home/End、PageUp/PageDown、终端粘贴和 `Ctrl+U` 清空。

API Key 默认隐藏，`F2` 显示 / 隐藏。JSON、TOML 和 MCP 连接配置可能包含凭据，只有主动打开这些字段时才显示正文。格式错误时保留编辑内容；`F4` 查看错误详情。

供应商保留元数据、注释及核心保存规则，Codex 另有 `config.toml` 和代理推理参数 JSON 编辑入口。TOML 的全局设置变更会影响其他供应商，已运行的 Codex 需重新启动。新增第一家供应商可能由核心规则设为当前供应商。Antigravity 卡片在下次启动时使用新值；启动时暂时恢复普通终端，子进程结束后返回 TUI。

Claude 编辑原生 `ANTHROPIC_*` 配置，沿用核心编辑器的全局设置合并和冲突保护。OpenCode 供应商管理、代理、路由和聚合统一使用 V2 的 `providers`、`package`、`settings`。自定义 ID 的供应商也可接入，但代理转发要求上游兼容 OpenAI Chat Completions。DSH 使用 `api`、`options`、`models` 配置，协议可在原始 JSON 中编辑。OpenCode / DSH 的模型字段是完整模型映射 JSON，例如 `{"model-one":{},"model-two":{}}`，不会将多模型配置压成单一模型。它们的原生供应商配置可以并存，`Enter` 同步所选供应商；DSH 路由模式下则更新该应用的路由。OpenCode / DSH 获取远端模型前需要填写 API 地址。

MCP 新增默认停用；JSON 支持 stdio 的 `command` / `args` / `env` 和 HTTP/SSE 的 `type` / `url` / `headers`。空格只切换当前应用，编辑保留其他应用开关，删除会从所有启用的应用移除。

提示词新增默认停用，启用后同步到该应用的提示词文件。已启用的模板需先停用才能删除。供应商、MCP 和提示词编辑会检查外部修改冲突；冲突时保留草稿，取消后刷新、重新打开并合并。

技能安装 / 更新 / 同步 / 卸载均调用核心服务，遵守目录冲突保护与本地修改备份规则。移除仓库不会卸载已经安装的技能。

## 供应商模式与聚合

按 `2` 打开「供应商」，Claude / Codex / OpenCode / DSH / Antigravity 下用大写 `A` / `T` / `D` 切换聚合 / 路由 / 直连模式，按 `g` 打开聚合成员。聚合成员页归属当前应用的供应商，`Esc` 清除搜索后返回供应商页。进入聚合前会确保独立本地路由服务已就绪，再同步客户端配置与模型目录；退出 TUI 后后台服务继续运行。聚合页可搜索供应商，同名模型共用模型池，成功时沿用当前账号、上游可重试失败时切换并故障转移，独有模型按账号发布。采用聚合目录的 `c` 操作仅适用于 Codex。

已有监听服务须通过 CC Switch 代理状态检查；端口被其他程序占用时，模式切换会报错并保留客户端配置。未指定供应商时沿用历史路由；历史路由已被删除则回退到当前直连供应商。显式指定不存在的供应商 ID 仍会报错。

默认供应商不能直接从聚合移除，先将另一家设为默认。成员顺序与桌面端供应商排序共用。供应商页大写 `D`（聚合成员页小写 `d`）恢复直连供应商并保留聚合名单。已运行的 Codex 可能需要重启才能读取新的模型目录，聚合页会显示对应提示。`c` 会清除供应商指定的其他模型目录路径，改用 CC Switch 聚合目录，执行前需确认。

## 会话与用量

```text
cc-switch-cli --app codex sessions list --limit 20 --offset 0 --json
cc-switch-cli sessions search 关键词 --all --json
cc-switch-cli --app codex sessions show <ID> --limit 20 --json
cc-switch-cli --app codex sessions resume <ID> --print
cc-switch-cli --app agy sessions sync-usage --json
cc-switch-cli --app codex usage summary --range 7d --json
```

默认选择 CLI 白名单中的第一个应用。`sessions` 的 `--all` 只遍历这个白名单，不能与 `--app` 同用。查询会话不需要 CC Switch 数据库。列表按最近活动降序排列，搜索仅匹配 ID、标题、摘要和项目目录。列表和正文支持 `--offset`、`--limit`（默认 20，最大 100）；分页限制输出量，不减少扫描的文件数。`show` 返回纯文本，每条最多 4096 个字符，截断时标记 `truncated`。同一 ID 有多份来源时，`show` 和 `resume` 必须用 `--source` 指定列表里的 `sourcePath`。`resume --print` 只输出恢复命令，不执行。

`sessions sync-usage` 显式写入现有账本，和桌面同步共用文件锁。结果包含 `imported`、`skipped`、`failed`（错误数）、`deferredFiles` 和 `errors`。成功或无需导入退出 0，失败退出 1，部分成功或有延后文件退出 2。`usage summary` 只读已有账本，按 `today`、`7d` 或 `30d` 的本地自然日查询，含今天，返回总计及两种分组。`proxy usage` 仍只控制 CLI 代理的记录开关。

## 本地路由与出站代理

按 `6` 打开「本地路由」，管理共享监听服务。首页、路由页和 `proxy show` 分开显示 CLI 后台进程、代理监听就绪状态和当前应用的接入状态。监听地址、端口和服务启停由接入应用共用；供应商路由、聚合名单、重试和超时按应用独立。OpenCode 使用原生配置。Codex 调用 Claude 模型仍使用 Codex 的路由配置，供应商协议转换发生在选定应用和供应商之后。

本地路由页 `x` 停止 CLI 后台进程并分离客户端，保留模式与聚合名单；下次 `s` 会重新接上。停止共享服务会影响所有接入它的应用。

出站代理是访问供应商等网络服务时使用的代理，放在「配置与备份」页（`8`）的 `o` 入口，只需填写一个地址。各配置选择字段后 `Enter` 编辑，回到字段列表按 `Ctrl+S` 保存：

| 入口 | 配置内容 | 生效方式 |
| --- | --- | --- |
| 本地路由 `e` 监听配置 | 全局 IPv4 / IPv6 监听地址、1–65535 端口 | 先 `x` 停止服务并分离客户端，再编辑保存，最后 `s` 启动；桌面端启动的服务需在桌面端停止 |
| 本地路由 `p` 请求参数 | 当前应用重试次数、流式首字 / 静默超时、非流式总超时 | 保存后重启已运行的后台服务；保留其他应用参数和熔断设置 |
| 配置与备份 `o` 出站代理 | 一个 HTTP、HTTPS、SOCKS5 或 SOCKS5H URL，支持带认证信息 | TUI 请求立即使用新值；已运行的 CLI / 桌面端本地路由服务需重启 |

出站代理 URL 在字段列表和编辑器中默认隐藏，编辑器内 `F2` 显示 / 隐藏，留空清除显式代理设置，后续连接按核心服务的环境代理规则处理。配置只合并用户修改的字段，检测到同一字段被外部修改时保留草稿并报错。

对应的模式切换也可直接从 CLI 执行：

```bash
cc-switch-cli --app codex proxy mode aggregation
cc-switch-cli --app codex proxy mode aggregation <provider-id>
cc-switch-cli --app codex proxy mode route
cc-switch-cli --app codex proxy mode direct
```

CLI 设置只修改用户改动的字段，保留 `cli.json` 中其他字段。损坏的文件会报错，修复后按 `r` 重读。

两个开关仅影响 CLI 自己的后台代理，已运行的代理需要重启：

```bash
cc-switch-cli --app codex proxy disable
cc-switch-cli --app codex proxy enable
```

TUI 的本地路由页也可执行这两个操作。它不会停止桌面端创建的代理进程。Antigravity 供应商页按 `Enter` 独立启动，按 `u` 确认后切换全局配置，不切换原生登录账号。

## 供应商检测

供应商页选择一项，按 `t` 测试连通性，按 `m` 获取模型列表。操作在后台执行，完成后显示可滚动的结果；失败时按 `F4` / `!` 查看完整错误。

- 连通性测试显示响应头耗时、HTTP 状态和重试次数，使用共享的出站代理配置。它只请求供应商地址，收到 401 / 403 / 5xx 也表示网络可达；不会发送模型生成请求、验证密钥、改变供应商或更新熔断状态。官方登录卡片没有独立检测地址时会明确提示。
- Codex API 供应商使用核心模型获取服务，支持 OpenAI 兼容列表、原生 Gemini 列表、完整端点配置，以及供应商自定义 User-Agent 和请求头。模型 ID 排序去重，显示数量及耗时；错误内容隐藏凭据。Codex 官方登录卡片的账号模型在 Codex 内查看。
- Antigravity 读取本机 `agy models`：API Key 卡片通过临时配置读取该运行时支持的模型，官方卡片读取已登录的运行时。未安装 `agy` 或登录不可用会给出错误。
- 模型列表仅用于查看，不自动写入供应商或聚合目录；关闭结果后可按 `e` 编辑供应商的模型字段。

## 后续功能候选

以下为候选；本次已实现聚合、代理配置和供应商检测：

| 优先级 | 功能 | 建议范围 |
| --- | --- | --- |
| 高 | 故障转移管理 | 队列顺序、健康状态、熔断重置 |
| 高 | 备份恢复 | 备份列表、恢复前预览与备份 |
| 中 | 用量筛选 | 按日期、供应商、模型筛选和导出 |
| 中 | 配置诊断 | 检查客户端配置、端口和模型目录异常 |
| 中 | 会话管理 | 搜索会话、查看详情、恢复入口 |
| 低 | 云同步 | 同步设置、状态与冲突处理 |

## 与参考项目的范围差异

参考项目中的会话历史回放界面、云同步设置、模型定价编辑、托管登录管理，以及它独有的其他应用页面尚未迁入。用量页默认只读取数据库，确认同步后才扫描当前应用的会话文件。配置页提供备份创建和恢复预览，不提供 SQL 导入。

输入或输出被重定向时，`tui` 会明确报错并退出。
