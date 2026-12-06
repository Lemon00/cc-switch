# 模块 01 代码审查报告：启动、生命周期与导航外壳

- **审查日期**：2026-12-05
- **审查范围**：模块 01（启动、生命周期与导航外壳），遵循 [模块划分](../module-map.md) 与 [代码审查约定](../code-review.md)。
- **代码基线**：`decouple-core` @ `ad1eaa9a`（工作树干净，本次仅输出审查文档，未修改任何产品或测试代码）。
- **覆盖维度**：代码质量、逻辑正确性、边界条件、错误处理与恢复、并发与状态一致性、性能与可维护性、既有测试漏检原因。

---

## 一、本轮审查范围与实际核查清单

### 1.1 源码覆盖清单

| 层次 | 已核查文件 | 核查重点 |
| --- | --- | --- |
| 前端启动与恢复入口 | `src/main.tsx`、`src/components/DatabaseUpgrade.tsx`、`src/lib/api/startup.ts`、`src/lib/api/startupDialog.ts`、`src/lib/modelsDevAutoSync.ts`、`src/lib/inputModality.ts`、`src/lib/disableContextMenu.ts`、`src/i18n/index.ts` | `get_init_error` 启动屏障、致命错误弹窗与退出、数据库版本过新恢复、首屏语言与定价同步 |
| 主窗口外壳与导航 | `src/App.tsx`、`src/components/shell/Sidebar.tsx`、`src/components/shell/AppPageHeader.tsx`、`src/components/shell/AppGlyph.tsx`、`src/components/shell/WindowControls.tsx`、`src/hooks/useSidebarCollapsed.ts`、`src/hooks/useSidebarStatus.ts`、`src/lib/navigation.ts`、`src/lib/unsavedChanges.ts`、`src/hooks/useTrayNavigation.ts`、`src/hooks/useStartupFailures.ts` | 侧栏与设置目录切换、恢复持久化视图/应用、快捷键、托盘带 ID 导航确认、未保存草稿保护、自绘窗口按钮与遮罩拖拽区 |
| 首次运行、改版提示与自更新 | `src/components/FirstRunNoticeDialog.tsx`、`src/components/shell/NewLayoutDialog.tsx`、`src/components/WhatsNewNotice.tsx`、`src/components/WhatsNewDialog.tsx`、`src/contexts/UpdateContext.tsx`、`src/lib/updater.ts`、`src/components/settings/AboutSection.tsx`、`src/components/settings/SettingsPage.tsx` | 新装欢迎框与老用户改版/更新摘要互斥契约、自动检查更新、下载进度、便携版分流、目录变更重启 |
| 桌面宿主启动与退出编排 | `src-tauri/src/main.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/startup.rs`、`src-tauri/src/lifecycle.rs`、`src-tauri/src/init_status.rs`、`src-tauri/src/lightweight.rs`、`src-tauri/src/app_store.rs`、`src-tauri/src/panic_hook.rs`、`src-tauri/src/frontend_hooks.rs`、`src-tauri/tauri.conf.json`、`src-tauri/src/commands/misc.rs`、`src-tauri/src/commands/settings.rs`、`src-tauri/src/tray.rs`（启动收敛、导航交付、主窗口唤起段） | 单实例唤起、配置目录覆盖、日志与崩溃钩子、DB 预检与 JSON 迁移重试、静默/轻量/交互启动可见性、关闭拦截、系统退出与重启互斥清理 |
| 核心库与 CLI 启动装配 | `crates/cc-switch-core/src/startup.rs`、`store.rs`、`composition.rs`、`runtime_hooks.rs`、`background.rs`、`mode/controller.rs`（`startup` / `detach_*` / `prepare_directory_restart`）、`mode/operation.rs`（`recover`）、`database/mod.rs`（`init_with_observer` / `stored_user_version_exceeds_supported`）、`services/skill.rs`（`migrate_skills_to_ssot`）；`crates/cc-switch-cli/src/main.rs`（`try_open_state` / `cli_hooks`） | 共享运行时、弱引用钩子装配、首次启动 MCP/提示词幂等导入、Skills SSOT 启动迁移、未完成文件操作前滚恢复、代理启动接管与目录切换分离 |
| 关联测试夹具 | `tests/integration/App.startup.test.tsx`、`tests/components/DatabaseUpgrade.test.tsx`、`tests/components/NewLayoutDialog.test.tsx`、`tests/components/WhatsNewNotice.test.tsx`、`tests/components/WindowControls.test.tsx`、`tests/components/shell/SidebarToday.test.tsx`、`tests/contexts/UpdateContext.test.tsx`、`tests/lib/updater.test.ts`、`tests/lib/navigation.test.ts`、`tests/lib/unsavedChanges.test.tsx`、`tests/hooks/useTrayNavigation.test.tsx`、`tests/hooks/useStartupFailures.test.tsx`、`tests/hooks/startupListeners.test.tsx`、`tests/msw/state.ts`、`src-tauri/src/commands/startup_tests.rs` | 核查覆盖范围及缺陷漏检根因 |

### 1.2 严重度分级标准

| 级别 | 定义 |
| --- | --- |
| **P0** | 数据丢失、崩溃闪退、安全漏洞 |
| **P1** | 核心业务功能失效、关键恢复链路中断、配置/操作永久卡死 |
| **P2** | 特定场景功能异常、跨层契约不一致、未保存草稿丢失风险、明显交互/性能缺陷 |
| **P3** | 边缘场景瑕疵、资源冗余开销、可维护性与测试基础设施问题 |

---

## 二、已确认问题汇总表

| 编号 | 严重度 | 维度 | 简要描述 | 主要位置 |
| --- | --- | --- | --- | --- |
| M01-01 | **P1** | 逻辑正确性 / 跨层契约 | 首次欢迎弹窗与升级提示跨层契约断裂，升级老用户误弹欢迎框并永久吞掉 `NewLayoutDialog` 与 `WhatsNewNotice` | `src-tauri/src/startup.rs:300-360`、`src/components/FirstRunNoticeDialog.tsx:22-38` |
| M01-02 | **P1** | 错误处理 / 并发恢复 | 数据库版本只读预检未设 `busy_timeout`，且 `db_version_check_failed` 走无重试强制退出链路 | `crates/cc-switch-core/src/database/mod.rs:301-314`、`src-tauri/src/startup.rs:114-146`、`src/main.tsx:123-139` |
| M01-03 | **P1** | 状态一致性 / 崩溃恢复 | `mode::operation::recover` 用发布循环前的旧 `positions` 计算 `files_publish_complete`，可致首轮恢复失败或应用写入永久锁死 | `crates/cc-switch-core/src/mode/operation.rs:236-246, 282-325` |
| M01-04 | **P2** | 边界条件 / 键盘交互 | 全局快捷键 `Ctrl+\` 与 `Ctrl+,` 未排除 `AltGr`（`ctrlKey + altKey`）及模态遮罩态，德语等键盘无法在输入框打出 `\` | `src/hooks/useSidebarCollapsed.ts:144-153`、`src/App.tsx:780-805` |
| M01-05 | **P2** | 数据保护 / 生命周期 | 窗口关闭直接退出（`minimize_to_tray_on_close = false`）与进入轻量模式（销毁窗口）绕过 `hasUnsavedChanges()` 保护 | `src-tauri/src/lib.rs:447-481`、`src/components/shell/WindowControls.tsx:126`、`src-tauri/src/lightweight.rs:33-40` |
| M01-06 | **P2** | 网络契约 / 状态生命周期 | 应用自更新全链路未接入全局出站代理（`global_proxy_url`）；关于页下载状态脱离组件生命周期且重入报错会误弹浏览器 | `src/lib/updater.ts:30-32`、`src-tauri/src/commands/settings.rs:13-23`、`src/components/settings/AboutSection.tsx:51, 120-156` |
| M01-07 | **P2** | 启动迁移 / 数据一致性 | 启动期 Skills SSOT 迁移在快照仅含已退役应用时跳过全部现存应用目录，快照目录缺失时写入无文件支撑的幽灵记录 | `crates/cc-switch-core/src/services/skill.rs:4443-4565`、`src-tauri/src/startup.rs:272-290` |
| M01-08 | **P2** | 窗口可见性 / 一次性状态竞态 | 启动期 `setup` 与 Windows `on_page_load` 早于装饰同步和工作区裁剪显示主窗口；静默启动隐藏窗口与卸载竞态提前消费一次性迁移/路由失败提示 | `src-tauri/src/lib.rs:400-415, 570-585`、`src-tauri/src/startup.rs:607-652`、`src/App.tsx:581-620`、`src/hooks/useStartupFailures.ts:13-29` |
| M01-09 | **P3** | 退出编排 / 退出码 | 启动阶段错误对话框等待期间关闭主窗口或触发 `⌘Q`，误走 `exit_after_setup_failure(app, 1)` 硬退出并绕过托盘/DB 收尾 | `src-tauri/src/lib.rs:1194-1197, 1327-1345`、`src-tauri/src/startup.rs:92-96, 154-157, 232-235` |
| M01-10 | **P3** | 性能 / 界面同步 | `App.tsx` 装饰同步依赖整个 `settingsData` 引用导致每次聚焦重复 IPC；`ModalDragStrip` 顶高仅首帧测量一次；启动无条件触发定价同步 | `src/App.tsx:434-445`、`src/components/shell/AppPageHeader.tsx:126-133`、`src/main.tsx:168-185` |
| M01-11 | **P3** | 可维护性 / 测试隔离 | 单测 `init_error_roundtrip` 永久污染进程全局 `INIT_ERROR`；`TauriOAuthStateProvider` 与 `CodexOAuthState` 注册存在启动顺序时间窗 | `src-tauri/src/init_status.rs:24, 128-141`、`src-tauri/src/frontend_hooks.rs:25-33`、`src-tauri/src/startup.rs:248, 496` |

---

## 三、问题详情与调用链分析

### [M01-01] [P1] 首次欢迎弹窗与升级提示跨层契约断裂，升级老用户误弹欢迎框并永久吞掉 `NewLayoutDialog` 与 `WhatsNewNotice`

- **问题位置**：
  - 后端启动判定：[src-tauri/src/startup.rs:300-304, 356-360](../../src-tauri/src/startup.rs#L300-L360)、[crates/cc-switch-core/src/settings.rs:630, 778](../../crates/cc-switch-core/src/settings.rs#L630)
  - 前端欢迎弹窗：[src/App.tsx:1610-1614](../../src/App.tsx#L1610-L1614)、[src/components/FirstRunNoticeDialog.tsx:22-38](../../src/components/FirstRunNoticeDialog.tsx#L22-L38)
  - 级联受阻组件：[src/components/shell/NewLayoutDialog.tsx:44-47](../../src/components/shell/NewLayoutDialog.tsx#L44-L47)、[src/components/WhatsNewNotice.tsx:37-42](../../src/components/WhatsNewNotice.tsx#L37-L42)
- **触发条件**：从尚未引入 `firstRunNoticeConfirmed` 的旧版本升级（包括从 `config.json` 迁移或已有非空 `cc-switch.db` 的老用户），或 `settings.json` 重建但数据库已有供应商数据时启动应用。
- **具体表现与判断依据**：
  1. 后端 `startup.rs:300-360` 读取 `first_run_already_confirmed` 与 `fresh_install_at_startup = app_state.db.is_providers_empty().unwrap_or(false)` 后，按注释“老用户 / 已确认的路径由 `fresh_install_at_startup` 自行拦截，这里不做写入”仅输出一条 `log::info!("✓ First-run welcome notice pending")`，**既没有在 `!fresh_install_at_startup` 时将 `first_run_notice_confirmed` 写为 `Some(true)`，也没有向前端提供任何查询 `fresh_install_at_startup` 的接口**（全仓检索 `first_run_notice_confirmed` 无任何 Rust 写入点）。
  2. 前端 `FirstRunNoticeDialog.tsx:22-24` 的注释与代码却反向假设：“后端启动时已经决定好要不要弹：条件不满足的话字段会立即被写成 `true`，所以前端这里只需要判空即可”，直接以 `settings.firstRunNoticeConfirmed !== true` 打开弹窗。
  3. 当老用户点击「我知道了」或关闭该欢迎框时，`FirstRunNoticeDialog.tsx:30-37` 按“新装用户看的就是新界面、新版本”的假设，同时保存：
     ```ts
     firstRunNoticeConfirmed: true,
     newLayoutNoticeConfirmed: true,
     independentWhatsNewSeenVersion: markSeen(settings.independentWhatsNewSeenVersion, version),
     ```
  4. 而专为老用户准备的 `NewLayoutDialog`（要求 `settings.firstRunNoticeConfirmed === true && settings.newLayoutNoticeConfirmed !== true`）和 `WhatsNewNotice`（要求 `settings.firstRunNoticeConfirmed === true`）在欢迎框关闭前因 `firstRunNoticeConfirmed` 为 `undefined` 被挂起，欢迎框关闭瞬间又被直接标记为“已读”。
- **潜在影响**：
  - 所有未写过 `firstRunNoticeConfirmed` 的存量升级老用户都会错误收到面向全新安装的「欢迎使用 CC Switch」引导；
  - 专为升级老用户设计的「界面改版了」（`NewLayoutDialog`）对该群体 **100% 不可达**，升级首轮的 `WhatsNewDialog` 更新摘要也被一并静默吞没。
- **既有测试漏检原因**：
  - 单元测试 [tests/components/NewLayoutDialog.test.tsx:39, 106](../../tests/components/NewLayoutDialog.test.tsx#L39) 直接手工构造 `mocks.settings = { firstRunNoticeConfirmed: true }` 代表老用户、`undefined` 代表新装用户，未覆盖真实后端 `startup.rs` 产出的 `settings` 状态；
  - 集成测试 [tests/integration/App.startup.test.tsx:225-230](../../tests/integration/App.startup.test.tsx#L225-L230) 在默认已有 4 个供应商的 `tests/msw/state.ts` 夹具下实际触发了该 Bug（`FirstRunNoticeDialog` 弹出并将侧栏设为 `aria-hidden`），但测试辅助函数用 `getByRole("button", { name, hidden: true })` 绕过了模态遮挡，未能将其识别为产品缺陷。

---

### [M01-02] [P1] 数据库版本只读预检未设 `busy_timeout`，且 `db_version_check_failed` 走无重试强制退出链路

- **问题位置**：
  - [crates/cc-switch-core/src/database/mod.rs:243-246, 301-314](../../crates/cc-switch-core/src/database/mod.rs#L301-L314)（`Database::stored_user_version_exceeds_supported`）
  - [src-tauri/src/startup.rs:114-162](../../src-tauri/src/startup.rs#L114-L162)（`initialize`）
  - [src/main.tsx:52-104, 123-139](../../src/main.tsx#L123-L139)（`bootstrap` / `handleConfigLoadError`）
- **触发条件**：GUI 启动瞬间，`cc-switch-cli`（例如 CLI 后台代理写入请求日志、CLI 执行切换或备份）正在对 `cc-switch.db` 持有写锁或恢复回滚日志；或数据库出现瞬态锁占用。
- **具体表现与判断依据**：
  1. `Database::init_with_observer`（`database/mod.rs:245`）专门配置了 `conn.busy_timeout(Duration::from_secs(5))`（注释明确说明 `GUI + CLI/tray may share the DB; wait briefly instead of failing immediately with SQLITE_BUSY`），且失败后在 `startup.rs:148-162` 进入 `show_database_init_error_dialog` 循环供用户点击「重试」。
  2. 但在 `open_database()` 之前新增的预检 `stored_user_version_exceeds_supported(&db_path)` 使用 `Connection::open_with_flags(..., SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX)` 打开连接并立即查询 `PRAGMA user_version`，**未设置任何 `busy_timeout`（SQLite 默认为 0ms 立即返回 `SQLITE_BUSY`）**。
  3. 一旦预检返回 `Err(e)`，`startup.rs:132-145` 不提供重试循环，直接写入 `InitErrorPayload { kind: Some("db_version_check_failed"), error: "无法确认数据库版本是否兼容当前应用…。请检查文件权限与磁盘状态后重试，或升级应用。" }`，拉起主窗口并结束 `initialize()`。
  4. 前端 `main.tsx:123-139` 只对 `initError?.kind === "db_version_too_new"` 渲染 `<DatabaseUpgrade />`；`db_version_check_failed` 落入 `handleConfigLoadError(initError)`，弹出仅有确定按钮的原生错误框后立即调用 `await exit(1)` 终止进程——与错误文案中的“重试，或升级应用”不一致，且在开机静默启动/轻量模式下也会强行弹窗并退出后台服务。
- **潜在影响**：GUI 与 CLI 共享数据库时的短暂写锁竞争会导致桌面端启动直接失败退出，无法自动等待锁释放，也无法在界面内点击重试。
- **既有测试漏检原因**：`DatabaseUpgrade.test.tsx` 仅测试前端组件在收到 `db_version_too_new` 后的交互；缺乏 `stored_user_version_exceeds_supported` 在并发写锁下的集成测试，也未覆盖 `db_version_check_failed` 从 `startup.rs` 到 `main.tsx` 的跨层处理契约。

---

### [M01-03] [P1] `mode::operation::recover` 使用发布前的旧 `positions` 计算 `files_publish_complete`，可致首轮恢复失败或应用写入永久锁死

- **问题位置**：
  - [crates/cc-switch-core/src/mode/operation.rs:236-246, 282-325](../../crates/cc-switch-core/src/mode/operation.rs#L282-L325)（由 `src-tauri/src/startup.rs:253` `recover_on_startup` 及 `mode::controller::startup` → `lock_settled` 调用）
- **触发条件**：上次切换/接管在 `pending.published = true` 后崩溃（部分文件尚处写前状态 `At::Pre`），重启恢复时 `commit_target(&pending.target)` 遇到永久性目标错误（`is_permanent_commit_target_failure`，例如目标供应商已被删除）。
- **具体表现与判断依据**：
  1. `recover` 在第 236–246 行先扫描磁盘文件构建初始快照 `positions: Vec<At>`（其中未完成发布的文件为 `At::Pre`）。
  2. 第 282–302 行遍历 `pending.files.iter().zip(&positions)`，对 `At::Pre` 的文件执行 `publish(file)?` 将新内容替换上线（若暂存文件 `.tmp` 已丢失或损坏则推入 `skipped`），但**并未同步更新 `positions` 中的元素状态**。
  3. 第 304 行计算 `let files_publish_complete = positions.iter().all(|at| !matches!(at, At::Pre));` 时，检查的仍是发布循环**之前**的 `positions`：
     - **情形 A（暂存文件正常并已在第 301 行完成发布）**：此时所有客户端文件实际上均已上线，但因旧 `positions` 仍含 `At::Pre`，`files_publish_complete` 恒为 `false`，导致第 308–323 行的永久性失败逃生分支（清理 `pending` 防止死锁）在首轮恢复中不生效，直接把错误原样抛回调用方；
     - **情形 B（某个 `At::Pre` 文件的临时暂存文件 `.tmp` 已丢失，`!staged_ok` 进入 `skipped`）**：磁盘目标文件永远停留在写前内容（每次重进 `recover` 都判定为 `At::Pre`），暂存文件也无法再生，`files_publish_complete` 在**未来每一次启动与每一次写入前恢复中永远为 `false`**。一旦 `commit_target` 报 `is_permanent_commit_target_failure`，`pending` 永远不会被清理。
- **潜在影响**：情形 A 导致启动首次恢复不必要地失败报错；情形 B 导致该客户端的所有模式切换、供应商保存和启动接管永久报错 `mode.unsettled`（除非用户手工删除 `~/.cc-switch/live-state.json`）。
- **既有测试漏检原因**：`operation.rs` 针对 `is_permanent_commit_target_failure` 的单测仅覆盖了崩溃前所有文件已处于 `At::Planned`（即进入 `recover` 前 `positions` 已全为 `At::Planned`）的场景，未覆盖“部分文件在 `recover` 当轮完成补写或因暂存缺失跳过 + `commit_target` 永久失败”的组合路径。

---

### [M01-04] [P2] 全局快捷键 `Ctrl+\` 与 `Ctrl+,` 未排除 `AltGr`（`ctrlKey + altKey`）及模态遮罩态

- **问题位置**：
  - [src/hooks/useSidebarCollapsed.ts:144-153](../../src/hooks/useSidebarCollapsed.ts#L144-L153)
  - [src/App.tsx:780-805](../../src/App.tsx#L780-L805)
- **触发条件**：
  1. Windows 下使用德语（QWERTZ）、波兰语、捷克语等需要通过 `AltGr` 输入 `\` 的键盘布局，在任意输入框（配置目录路径、提示词、JSON/TOML 编辑器）内输入反斜杠 `\`；
  2. 任意平台在模态弹窗（如 `FirstRunNoticeDialog`、`DeepLinkImportDialog`、`ConfirmDialog`、`UsageScriptModal`）打开期间按 `Ctrl+,` / `⌘,`。
- **具体表现与判断依据**：
  - 在 Windows Chromium（WebView2）中，按下右手 `AltGr` 键派发的 `KeyboardEvent` 同时满足 `event.ctrlKey === true` 与 `event.altKey === true`。`useSidebarCollapsed.ts:146` 仅判断 `(event.metaKey || event.ctrlKey) && event.key === "\\"`（未像 `src/lib/inputModality.ts:23` 那样排除 `event.altKey`，也未排除 `event.shiftKey` 或 `event.defaultPrevented`），直接调用 `event.preventDefault()` 并折叠/展开侧栏。
  - `App.tsx:783` 的 `mod && event.key === ","` 同样未排除 `event.altKey` / `event.shiftKey`，且该分支位于第 789 行 `if (document.body.style.overflow === "hidden") return;` 之前，模态框锁定背景时仍会触发底层视图切换到设置页。
- **潜在影响**：受影响键盘布局的 Windows 用户在全应用所有文本框和代码编辑器中均无法直接键入 `\`（输入 Windows 路径或转义字符时直接触发侧栏开合）；模态框开启时快捷键可穿透遮罩修改底层导航状态。

---

### [M01-05] [P2] 窗口关闭直接退出（`minimize_to_tray_on_close = false`）与进入轻量模式（销毁窗口）绕过 `hasUnsavedChanges()` 保护

- **问题位置**：
  - [src-tauri/src/lib.rs:447-481](../../src-tauri/src/lib.rs#L447-L481)（`WindowEvent::CloseRequested`）
  - [src/components/shell/WindowControls.tsx:120-129](../../src/components/shell/WindowControls.tsx#L120-L129)（自绘关闭按钮 `getCurrentWindow().close()`）
  - [src-tauri/src/lightweight.rs:33-40](../../src-tauri/src/lightweight.rs#L33-L40)（`enter_lightweight_mode_unlocked` → `window.destroy()`）
  - [src/App.tsx:670-675](../../src/App.tsx#L670-L675)（`confirmLeave`）
- **触发条件**：用户在供应商全屏表单、提示词编辑器、MCP 编辑面板或设置目录页存在未保存修改（`hasUnsavedChanges() === true`）或进行中的管理操作（`managementBusy === true`）时：
  1. 关闭了「关闭窗口时最小化到托盘」偏好，点击窗口右上角关闭按钮（原生标题栏或自绘 `<WindowControls />`）；
  2. 或从托盘菜单/托盘面板点击切换进入「轻量模式」。
- **具体表现与判断依据**：
  - 应用内侧栏切换、`Escape` 返回与托盘导航均经过 `confirmLeave` 弹窗确认放弃草稿；
  - 但 `<WindowControls />` 关闭按钮直接调用 `getCurrentWindow().close()`，Rust 端 `CloseRequested` 在 `!settings.minimize_to_tray_on_close` 分支无条件调用 `api.prevent_close(); window.app_handle().exit(0);` 直接进入进程退出清理；`enter_lightweight_mode_unlocked` 也直接调用 `window.destroy()` 销毁主窗口 WebView，两处均不检查前端 `hasUnsavedChanges()` 或 `managementBusy`。
- **潜在影响**：用户未保存的编辑内容在点击关闭窗口（非最小化到托盘配置下）或开启轻量模式时无确认提示即全部丢失。

---

### [M01-06] [P2] 应用自更新全链路未接入全局出站代理（`global_proxy_url`）；关于页下载状态脱离组件生命周期且重入报错会误弹浏览器

- **问题位置**：
  - [src/lib/updater.ts:30-32](../../src/lib/updater.ts#L30-L32)（`checkForUpdate`）
  - [src-tauri/src/commands/settings.rs:13-23, 318-378, 413-422](../../src-tauri/src/commands/settings.rs#L13-L23)（`app_updater_builder` / `install_update_and_restart` / `check_app_update_available`）
  - [src/components/settings/AboutSection.tsx:51, 120-156](../../src/components/settings/AboutSection.tsx#L120-L156)
- **触发条件**：
  1. 用户在「设置 → 网络」配置了全局出站代理（`global_proxy_url`）以访问 GitHub，但本机未开启系统级环境变量代理或 TUN；
  2. 用户在「设置 → 关于」点击「更新到 vX.Y.Z」开始下载安装包后，切换到其他设置分组或离开设置页再返回「关于」页并再次点击按钮。
- **具体表现与判断依据**：
  1. **出站代理缺失**：`startup.rs:523` 初始化了 `db.get_global_proxy_url()` 供核心 HTTP 客户端、模型目录拉取和工具生命周期脚本使用；但 `app_updater_builder`（`commands/settings.rs:13-23`）构造 `tauri_plugin_updater::UpdaterBuilder` 时未读取 `db.get_global_proxy_url()` 调用 `.proxy(...)`，前端 `src/lib/updater.ts:32` 直接调 `@tauri-apps/plugin-updater` 的 `check()` 同样不走应用内出站代理。
  2. **下载生命周期与错误回退缺陷**：后端 `install_update_and_restart` 已推送 `update-download-progress` 事件（`DatabaseUpgrade.tsx` 已接入），但 `AboutSection.tsx` 既未订阅下载进度，又把 `isDownloading` 保存在局部 `useState` 中。由于 `SettingsPage.tsx:360-517` 按当前 `section` 条件渲染，切离 `about` 分组即卸载 `AboutSection`；切回后 `isDownloading` 变回 `false`，按钮恢复可点。此时再次点击会触发后端 `RESTART_UPDATE_LOCK.try_lock()` 失败返回 `"应用正在更新或重启，请等待当前操作完成"`，进入 `AboutSection.tsx:139-147` 的 `catch` 块：不仅弹出「更新失败」Toast，还自动调用 `settingsApi.checkUpdates()` 拉起外部浏览器打开发布页，而首个后台下载任务完成后又会突然杀进程重启应用。
- **潜在影响**：仅依赖应用内全局出站代理的用户无法完成自动/手动更新检查与安装（且每次启动后台挂起 30 秒超时）；关于页更新下载期间切页交互存在状态丢失与误拉起浏览器的体验缺陷。

---

### [M01-07] [P2] 启动期 Skills SSOT 迁移在快照仅含已退役应用时跳过全部现存应用目录，快照目录缺失时写入无文件支撑的幽灵记录

- **问题位置**：
  - [src-tauri/src/startup.rs:272-290](../../src-tauri/src/startup.rs#L272-L290)
  - [crates/cc-switch-core/src/services/skill.rs:4443-4565](../../crates/cc-switch-core/src/services/skill.rs#L4443-L4565)（`migrate_skills_to_ssot`）
- **触发条件**：数据库携带 `skills_ssot_migration_pending = true` 及 `skills_ssot_migration_snapshot` 执行启动期自动迁移时：
  1. `snapshot` 中仅包含已退役客户端（如 `gemini`、`openclaw`、`pi`）或非法目录名；
  2. 或 `snapshot` 中记录的某个受支持客户端技能目录在升级前已被用户在磁盘上手动删除。
- **具体表现与判断依据**：
  1. `skill.rs:4443` 在过滤非法 `directory` 和解析 `AppType` **之前**就定下了 `let has_snapshot = !snapshot.is_empty();`。当 `snapshot` 里只有退役应用（第 4455 行 `row.app_type.parse::<AppType>()` 返回 `Err`）时，`discovered` 为空但 `has_snapshot` 仍为 `true`；随后第 4494 行扫描各受支持应用目录时因 `if has_snapshot && !discovered.contains_key(&dir_name) { continue; }` 跳过了所有磁盘技能，最后 `replace_skills_for_migration` 提交空结果并清除 `skills_ssot_migration_pending`，导致用户本地现存的 Claude/Codex 技能漏迁。
  2. 当 `snapshot` 中的 `row.directory` 对应受支持应用，但磁盘上 `app_dir/<dir>` 与 `ssot_dir/<dir>` 均不存在时，`discovered` 仍保留该键，第 4528–4564 行在未检查 `ssot_path.exists()` 的情况下用回退名称构造 `InstalledSkill` 写入数据库，产生无底层目录支撑的幽灵技能记录。
- **潜在影响**：五应用收敛后从含退役客户端记录的旧库升级时可能漏迁受支持客户端的本地技能，或残留指向不存在目录的损坏记录。

---

### [M01-08] [P2] 启动期 `setup` 与 Windows `on_page_load` 早于装饰同步和工作区裁剪显示主窗口；静默启动隐藏窗口与卸载竞态提前消费一次性迁移/路由失败提示

- **问题位置**：
  - 窗口显示时序：[src-tauri/src/tauri.conf.json:15-29](../../src-tauri/tauri.conf.json#L15-L29)、[src-tauri/src/lib.rs:398-416, 570-585](../../src-tauri/src/lib.rs#L398-L416)、[src-tauri/src/startup.rs:607-652](../../src-tauri/src/startup.rs#L607-L652)
  - 一次性提示消费：[src/App.tsx:581-620](../../src/App.tsx#L581-L620)、[src/hooks/useStartupFailures.ts:13-29](../../src/hooks/useStartupFailures.ts#L13-L29)、[src-tauri/src/init_status.rs:82-88, 119-122](../../src-tauri/src/init_status.rs#L82-L88)
- **触发条件**：
  1. 常规非静默启动（尤其是升级后首次启动、数据库预备份或导入耗时较长时）；
  2. 开启 `silent_startup = true`（且 `lightweight_mode = false`）静默启动，或 `useStartupFailures` 在 `take_startup_attach_failures` IPC 在途时组件卸载（含开发态 `React.StrictMode` 双重挂载、启动后立即切入轻量模式）。
- **具体表现与判断依据**：
  1. **窗口装饰闪烁与位置跳动**：`tauri.conf.json` 未设置 `"decorations": false`（默认为 `true`）。`lib.rs:571-577` 在 `setup` 中创建主窗口后，macOS/Linux 立即调用 `window.show()`；Windows 则在 `lib.rs:410` 的 `on_page_load` 完成（此时前端仅渲染 `Loading...`、仍在等待 `get_init_error`）时立即 `window.show()`。而 `window.set_decorations(...)` 与 `window_fit::fit_to_work_area(&window)` 直到 `startup::initialize` 末尾（`startup.rs:612-622`）才执行（对比 `lightweight.rs:87-101` 重建窗口时严格先设装饰和裁剪再 `show()`），导致启动阶段先露出原生系统标题栏或未裁剪的越界位置，初始化完成后再跳变。
  2. **一次性状态被隐藏窗口或已卸载挂载消费**：
     - `silent_startup = true` 时主窗口在后台隐藏创建并挂载 `<App />`，`App.tsx:584, 600` 立即调用 `get_migration_result` 与 `get_skills_migration_result` 将后端一次性状态取空（`take_*`），在不可见窗口中弹出数秒后自动消失的 Toast（含 Skills SSOT 迁移失败报错），用户真正打开窗口时无法获知迁移异常；
     - `useStartupFailures.ts:16-17` 调用无 peek/ack 机制的破坏性读取 `proxyApi.takeStartupAttachFailures()`（后端 `std::mem::take` 清空列表），若 Promise 返回前组件已卸载（`if (disposed) return;`），已取走的失败快照直接被丢弃（对比 `useTrayNavigation` 已采用 `peek` + `acknowledge(id)` 避免此问题）。
- **潜在影响**：Windows / Linux（自绘按钮开启时）冷启动可见标题栏闪现与位置跳动；静默启动或窗口切换竞态下用户丢失一次性迁移报错与代理退回直连告警。

---

### [M01-09] [P3] 启动阶段错误对话框等待期间关闭主窗口或触发 `⌘Q`，误走 `exit_after_setup_failure(app, 1)` 硬退出

- **问题位置**：
  - [src-tauri/src/lib.rs:439-445, 1007-1035, 1145-1165, 1194-1197, 1327-1345](../../src-tauri/src/lib.rs#L1327-L1345)
  - [src-tauri/src/startup.rs:92-96, 154-157, 195-198, 232-235](../../src-tauri/src/startup.rs#L232-L235)
- **触发条件**：启动阶段弹出旧配置加载失败、数据库初始化失败或 JSON 迁移失败原生对话框期间，用户点击主窗口关闭按钮（调用 `exit(0)`）或在 macOS 按 `⌘Q`（触发 `RunEvent::Exit`）。
- **具体表现与判断依据**：窗口关闭或系统退出会将 `USER_EXIT_IN_PROGRESS` 设为 `true` 并在异步退出任务中等待 `wait_for_startup().await`；此时 `wait_for_recovery_choice`（`lib.rs:1336`）检测到 `USER_EXIT_IN_PROGRESS` 返回 `false`，`startup.rs` 将其等同于点击对话框「退出」按钮，直接在阻塞线程调用 `exit_after_setup_failure(app, 1)` → `std::process::exit(1)`。
- **潜在影响**：用户正常关闭窗口的退出码 `0` 被改写为异常退出码 `1`，且在第 234 行（数据库已打开后 JSON 迁移失败）等场景下跳过了主退出路径的 `wait_for_db_quiescent` 与统一收尾。

---

### [M01-10] [P3] `App.tsx` 装饰同步依赖整个 `settingsData` 引用导致每次聚焦重复 IPC；`ModalDragStrip` 顶高仅首帧测量一次；启动无条件触发定价同步

- **问题位置**：
  - [src/App.tsx:434-445](../../src/App.tsx#L434-L445)
  - [src/components/shell/AppPageHeader.tsx:126-133](../../src/components/shell/AppPageHeader.tsx#L126-L133)
  - [src/main.tsx:168-185](../../src/main.tsx#L168-L185)
- **具体表现与判断依据**：
  1. `App.tsx:445` 的 `useEffect` 依赖数组为 `[useAppWindowControls, settingsData]`。由于全局 Query 默认 `staleTime: 0` 且开启 `refetchOnWindowFocus: true`，每次窗口重获焦点或收到云同步状态事件都会生成新的 `settingsData` 引用，即使 `useAppWindowControls` 未变（甚至在恒为固定值的 Windows 与 macOS 上），也会反复调用 `getCurrentWindow().setDecorations(...)` IPC。改为依赖 `Boolean(settingsData)`（且仅在需要动态切换装饰的平台执行）即可消除冗余调用。
  2. `AppPageHeader.tsx:126-133` 中 `usePageHeaderBottom()` 仅在首次挂载 `useLayoutEffect(..., [])` 查询一次 `#content-area header` 的 `bottom`。当启动弹窗（如欢迎弹窗、深链接弹窗）打开时若底层懒加载页面尚未挂载 `header`、或异步环境变量冲突横幅（`EnvWarningBanner`）在弹窗打开后才渲染插入，`ModalDragStrip` 内的 `<WindowControls />` 高度不会随之更新，在无系统标题栏模式下与底层页头按钮产生重影错位。
  3. 复核确认既有性能项：`main.tsx:168-185` 每次启动后台调用 `syncModelsDevPricingOnStartup()`，且失败分支也无条件 `invalidateQueries({ queryKey: MODELS_DEV_SYNC_CONFIG_QUERY_KEY })`；大库版本升级时的整库文件预备份（`database/mod.rs:277`）与后台 Codex 历史归桶整文件读写（`startup.rs:756-765`）仍是启动期主要 IO/内存热点（Codex 历史迁移的具体流式化归入模块 08 深入审查，数据库备份锁归入模块 14 深入审查）。

---

### [M01-11] [P3] 单测 `init_error_roundtrip` 永久污染进程全局 `INIT_ERROR`；`TauriOAuthStateProvider` 与 `CodexOAuthState` 注册存在启动顺序时间窗

- **问题位置**：
  - [src-tauri/src/init_status.rs:24, 60-66, 128-141](../../src-tauri/src/init_status.rs#L128-L141)
  - [src-tauri/src/frontend_hooks.rs:25-33](../../src-tauri/src/frontend_hooks.rs#L25-L33)、[src-tauri/src/startup.rs:242-250, 491-498](../../src-tauri/src/startup.rs#L242-L250)
- **具体表现与判断依据**：
  1. `init_status.rs` 的 `INIT_ERROR` 为进程级静态变量且未提供清理重置接口；单元测试 `init_error_roundtrip` 写入错误载荷后未清理，导致同一测试二进制内所有后续用例调用 `get_init_error()` 均返回 `Some(...)`（例如影响 `lib.rs:439` 的 `in_db_recovery` 判断）。
  2. `startup.rs:242` 创建 `AppState` 时内部已构造好 `app_state.codex_oauth_manager`，第 248 行注入 `tauri_hooks` 时 `TauriOAuthStateProvider` 却绕道 `app.try_state::<CodexOAuthState>()`，而 `CodexOAuthState` 直到第 496 行才调用 `app.manage(...)`。虽然当前 `mode::controller::startup` 在第 538 行（晚于第 496 行）执行因此未触发故障，但相比 CLI 的 `CliOAuthStateProvider`（直接持有 `WeakAppState`），桌面端多出了第 248–496 行之间约 250 行代码的隐式注册顺序耦合。

---

## 四、验证记录与边界说明

### 4.1 本次实际执行的只读验证

| 验证项 | 执行命令 | 结果 | 耗时 / 备注 |
| --- | --- | --- | --- |
| 四层架构依赖与静态环检查 | `pnpm check:layers` | ✅ 通过（6/6 规则自测通过，8 条登记例外吻合） | ~0.80s |
| 前端全量类型检查 | `pnpm typecheck`（`tsc --noEmit`） | ✅ 通过（0 错误） | ~40s |
| 模块 01 前端单元与集成测试 | `pnpm vitest run tests/integration/App.startup.test.tsx tests/components/DatabaseUpgrade.test.tsx tests/components/NewLayoutDialog.test.tsx tests/components/WhatsNewNotice.test.tsx tests/components/WindowControls.test.tsx tests/components/shell/SidebarToday.test.tsx tests/contexts/UpdateContext.test.tsx tests/lib/updater.test.ts tests/lib/navigation.test.ts tests/lib/unsavedChanges.test.tsx tests/hooks/useTrayNavigation.test.tsx tests/hooks/useStartupFailures.test.tsx tests/hooks/startupListeners.test.tsx` | ✅ 通过（13 个文件，85/85 用例全部通过） | 总计 35.24s（用例执行 11.98s） |
| Rust 核心与桌面测试目标编译链接 | `cargo +stable-x86_64-pc-windows-gnu test --locked --offline --manifest-path src-tauri/Cargo.toml --lib ...` 及 `crates/cc-switch-core/Cargo.toml --lib ...`（复用 `target/windows-gnu` 与隔离 `CC_SWITCH_TEST_HOME`） | ⚠️ 编译与链接均成功（`Finished test profile`），可执行文件启动受当前非交互沙盒限制报 `0xc0000142 (STATUS_DLL_INIT_FAILED)` | `src-tauri` 增量编译 2m38s，`cc-switch-core` 1.67s；工作树已核验 `git status` 完全干净 |

### 4.2 尚未覆盖的验证范围与跨模块边界

1. **受当前终端沙盒限制未实跑的部分**：Windows GNU 测试二进制的进程拉起（`STATUS_DLL_INIT_FAILED`），以及真实桌面环境下的原生托盘图标交互、macOS `RunEvent::Reopen` / `⌘Q`、Linux Wayland/X11 WebKitGTK 窗口装饰切换与 MSI/AppImage/Bundle 自更新实装重启。
2. **后续模块衔接边界**：
   - 前端全局 `QueryClient` 配置（`staleTime` / `refetchOnWindowFocus`）及缓存隔离归入 **模块 02（前端 API、Query 与共享状态）** 深入核查；
   - 代理运行期转发、熔断与故障转移细节归入 **模块 04**；
   - Skills 仓库与日常增删改同步细节归入 **模块 06**；
   - Codex 历史归桶迁移流式化归入 **模块 08**；
   - 托盘面板内部交互与深链接解析细节归入 **模块 13**；
   - SQLite 连接锁与整库备份基础设施归入 **模块 14**；
   - `live/` 与 `mode/operation.rs` 完整文件补丁与原子落盘归入 **模块 15**。
