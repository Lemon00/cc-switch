# 测试与验证

以下命令在仓库根目录执行，依据当前 `package.json`、各 crate 的 `Cargo.toml` 和测试目录核对。按修改范围选择测试；文档中的命令不构成当前工作树已全部通过的声明。

## 分层检查

在仓库根目录执行 `pnpm check:layers`。该命令先跑依赖规则的正反例，再核对生产代码中的具体依赖边。新增违规会报告调用文件与目标，已经消除的例外也必须从清单移除。检查包含非 Windows 条件编译的 Rust 源码，真实登录 shell、桌面窗口和托盘交互另做平台测试。[规则](../scripts/check-layers.mjs) · [例外](../scripts/layer-exceptions.json)

## 前端

```bash
pnpm install --frozen-lockfile
pnpm test:unit
pnpm vitest run tests/components/DeepLinkImportDialog.test.tsx
pnpm typecheck
```

[vitest.config.ts](../vitest.config.ts) 保存公共配置，[vitest.workspace.ts](../vitest.workspace.ts) 将 `src/` 与 `tests/` 中的 `*.test.*` 和 `*.spec.*` 分为互不重叠的两组。`logic` 组使用 Node 环境，不加载浏览器和界面 mock；未匹配纯逻辑清单的测试进入 `ui` 组，使用 jsdom。[setupGlobals.ts](../tests/setupGlobals.ts) 和 [setupTests.ts](../tests/setupTests.ts) 为 `ui` 准备环境；`tests/msw/tauriMocks.ts` 将 Tauri 调用接到测试用传输，MSW handlers 提供响应。组件测试并不启动真实 WebView。

| 场景                                   | 命令                                                                  | 验证范围                          |
| -------------------------------------- | --------------------------------------------------------------------- | --------------------------------- |
| 一批修改完成、测试公共配置变更或发布前 | `pnpm test:unit`                                                      | 两组全部用例                      |
| 只检查纯逻辑组                         | `pnpm test:unit:logic`                                                | workspace 清单内的纯逻辑测试      |
| 只检查界面与浏览器相关组               | `pnpm test:unit:ui`                                                   | 其余组件、hook、接口及集成测试    |
| 修改已知源文件后的快速反馈             | `pnpm test:unit:related src/utils/deepClone.ts`                       | Vitest 根据导入关系找到的关联测试 |
| 反复修改同一模块                       | `pnpm test:unit:watch tests/components/DeepLinkImportDialog.test.tsx` | 指定文件的监听与重跑              |

开发中先跑相关用例和受影响模块，一批修改完成后再做完整回归。`related` 依赖可分析的导入关系，不能保证发现动态路径、字符串引用或跨语言依赖；修改公共测试初始化、配置、共享夹具、依赖版本或无法明确影响范围时，应运行完整前端回归。没有匹配到关联测试时不能据此认定验证通过。

关联测试会包含间接调用方；像 `deepClone` 这样的公共函数可能关联很多界面文件，不保证筛选后很小。已知对应测试时优先传明确的文件或目录，需要仅检查某组时可显式追加 `--project logic` 或 `--project ui`，并说明这属于部分验证。

新增纯逻辑测试时核对 workspace 的匹配范围；需要 `window`、DOM、浏览器存储或公共 Tauri mock 的测试必须留在 `ui` 组，不能只依据 `.ts` 后缀判断。新增项目或调整分组后，核对完整运行收集到的文件和用例，避免重复执行或漏跑。公共配置不放项目专用的 `include` / `setupFiles` 数组，防止配置继承时数组追加导致组间混入。

测试使用 Vitest 内置 esbuild 的自动 JSX 转换，不加载生产构建的 React 插件；生产构建配置保持独立。保留进程池与测试隔离，默认最多 2 个 worker，避免 DOM 密集测试在本机高并发下争抢资源；不同机器可通过 CLI 覆盖，例如 `pnpm test:unit --maxWorkers=4 --minWorkers=1`，调整前后须实测速度与稳定性。首次优化的基准、验证范围及限制见 [测试提速记录](analysis/test-performance-2026-12-04.md)。

测量时顺序执行候选配置，不同时运行其他测试或重型编译。日常验证也避免重复启动全量任务；资源竞争既可能拖慢执行，也可能让本来能通过的异步用例超时。

异步读取的回归应覆盖迟到结果、应用切换、卸载、失败后重试和写入后刷新；使用真实 QueryClient 的测试可验证缓存失效与取消行为，而不只断言 mock 被调用。

## Rust 单元测试

核心库、桌面层与 CLI 分开测试。核心库单独测试会生成本地 `Cargo.lock`，该锁文件按仓库规则不提交；GUI/CLI 使用各自已提交的锁文件。

先设置隔离配置目录。PowerShell：

```powershell
$testHome = Join-Path (Get-Location) ('target/test-home-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $testHome | Out-Null
$env:CC_SWITCH_TEST_HOME = $testHome
```

macOS / Linux：

```bash
export CC_SWITCH_TEST_HOME="$(mktemp -d)"
```

然后分别运行：

```bash
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --lib -- --test-threads=1
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo test --locked --manifest-path crates/cc-switch-cli/Cargo.toml -- --test-threads=1
```

CLI 常规测试包含 [outbound_proxy.rs](../crates/cc-switch-cli/tests/outbound_proxy.rs)：它使用 Cargo 构建的真实 CLI 和隔离配置启动后台代理，确认数据库保存的出站 HTTP 代理实际接收到请求，并覆盖合法但不可达地址保留、无效地址清理和停止后的 PID/端口释放。仅测试核心初始化函数或本机上游直连，不能替代这项宿主入口回归。

该用例也通过真实 `backup preview/restore` 命令检查：恢复后第一条请求使用恢复的出站代理；运行时重载失败返回 503，修复后相同恢复代次可重试。[rescue.rs](../crates/cc-switch-cli/tests/rescue.rs) 验证旧字符串计划兼容，以及未接入客户端时的 `deferred` 结果、退出码和原生文件不变。单独运行出站代理用例：

```bash
cargo test --locked --manifest-path crates/cc-switch-cli/Cargo.toml --test outbound_proxy -- --test-threads=1
```

首次编译桌面 crate 前需准备 `dist/`：可运行 `pnpm build:renderer`，纯后端测试也可仅创建空目录（PowerShell：`New-Item -ItemType Directory -Force dist`；POSIX：`mkdir -p dist`）。空目录不能代替实际前端构建或桌面验收。

涉及进程环境、全局设置缓存或共享目录的 Rust 用例使用串行执行。测试夹具必须创建自身依赖的配置、应用安装目录并恢复环境；例如深链接夹具显式写入默认设置，Antigravity MCP 落盘用例先创建隔离安装目录。缺失文件应留给专门的失败场景测试，不应靠真实用户配置补齐。不要为运行测试修改 shell 的 `HOME` 或 `USERPROFILE`；需要改变这些变量的用例由自身 guard 管理。

诊断与预览的消息契约保存在 [reliability-messages.json](../tests/fixtures/reliability-messages.json)。核心测试从真实诊断/预览生成消息并核对该夹具，界面测试使用同一夹具验证翻译、参数和切换语言，避免手写英文 mock 掩盖后端中文消息。价格同步回归在本机不可达代理下验证过期缓存只用于离线查看，不改写价格或成功时间，并验证失败后可立即重试。

GNU 宿主工具链和 DLL/清单问题见 [Windows GNU 构建](windows-gnu-build.md)。共享 `CARGO_TARGET_DIR` 时 Cargo 会等待其他任务的构建锁；不要并发启动重复编译，也不要删除正在使用的锁文件。

### Rust 的日常反馈与耗时诊断

- 日常修改优先选 crate、测试目标和过滤器；例如仅检查 core 的 Codex 配置时，使用 `cargo test --manifest-path crates/cc-switch-core/Cargo.toml --lib codex_config:: -- --test-threads=1`。仍须先设置隔离的 `CC_SWITCH_TEST_HOME`。
- 合并一次修改内的相关过滤器，避免每修一个小问题就反复启动完整编译和全量测试。一批修改完成后按受影响层级运行完整回归。
- 分开记录 Cargo 的 `Finished ... in` 构建耗时与 `test result ... finished in` 执行耗时。测试过滤器减少运行用例，但不保证减少对应测试目标的编译工作。
- 重用稳定的构建目录、工具链、feature 和编译参数；不要为了每次验证新建构建目录或清理缓存。测试数据目录保持隔离，与可复用的编译缓存分开。
- 保留共享环境、全局缓存和目录相关用例的串行约束。只有在夹具隔离得到验证后，才考虑单独给独立用例增加并发。

## 模块 13：托盘、深链接与平台集成

前端回归：

```bash
pnpm vitest run tests/components/DeepLinkImportDialog.test.tsx tests/tray-panel tests/components/TrayPanel.test.tsx tests/components/TrayPanelUsageTab.test.tsx tests/components/TrayPanel.styles.test.ts tests/utils/deepLinkConfigPreview.test.ts tests/components/GeneralSection.trayStyle.test.tsx tests/hooks/useTrayNavigation.test.tsx
```

Rust 回归（多个过滤器按“或”匹配）：

```bash
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- deeplink:: tray:: tray_panel:: window_fit:: auto_launch:: --test-threads=1
```

| 测试入口                                                                                                                                   | 主要契约                                                   |
| ------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------- |
| [DeepLinkImportDialog.test.tsx](../tests/components/DeepLinkImportDialog.test.tsx)                                                         | 配置预览、单次提交、刷新失败、旧导入完成时保留新链接确认框 |
| [usePanelState.test.tsx](../tests/tray-panel/usePanelState.test.tsx)                                                                       | 通知合并、过期响应、失败保留快照和卸载                     |
| [TrayPanel.test.tsx](../tests/components/TrayPanel.test.tsx)、[TrayPanelUsageTab.test.tsx](../tests/components/TrayPanelUsageTab.test.tsx) | 显示序号、隐藏行为、用量缓存及错误重试                     |
| [parser.rs](../src-tauri/src/deeplink/parser.rs)、[deeplink/tests.rs](../src-tauri/src/deeplink/tests.rs)                                  | 输入预算、重复参数、类型、URL 校验、导入语义               |
| [provider.rs](../src-tauri/src/deeplink/provider.rs)                                                                                       | 配置合并、供应商 ID 唯一性                                 |
| [tray.rs](../src-tauri/src/tray.rs)、[tray_panel.rs](../src-tauri/src/tray_panel.rs)                                                       | 菜单数据、查询间隔溢出与面板几何                           |
| [window_fit.rs](../src-tauri/src/window_fit.rs)、[auto_launch.rs](../src-tauri/src/auto_launch.rs)                                         | 工作区和缩放边界、AppImage 启动路径选择                    |

这些用例覆盖可自动验证的逻辑；真实窗口线程、焦点、系统托盘、自启注册及平台装饰仍需对应平台的桌面测试。

## 集成、编译与发布检查

需要验证真实数据库和文件调用链时，单独选择集成目标，例如：

```bash
cargo test --locked --manifest-path src-tauri/Cargo.toml --test deeplink_import -- --test-threads=1
```

`src-tauri/tests/support.rs` 提供共享目录隔离；`src-tauri/tests/golden/` 的快照是测试输入/预期结果，不是可删除的闲置文档。

```bash
pnpm format:check
pnpm build:renderer
cargo fmt --manifest-path crates/cc-switch-core/Cargo.toml --check
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo fmt --manifest-path crates/cc-switch-cli/Cargo.toml --check
cargo check --locked --manifest-path src-tauri/Cargo.toml --tests
cargo build --locked --manifest-path crates/cc-switch-cli/Cargo.toml
```

`pnpm format:check` 只覆盖 `src/`，不包含文档和 `tests/`。单元测试、类型检查、编译、前端产物、安装包及桌面实测是不同验证项，报告时分别说明结果。

当前仓库的 [release.yml](../.github/workflows/release.yml) 在 tag 推送时检查更新摘要与发布元数据，再构建 Windows/Linux 产物；它不是全量测试矩阵，也没有 macOS 测试任务。当前版本摘要、发布正文缺失，版本清单或 tag 不一致，以及摘要结构不合法都会使校验失败。

## 独立版本发布回归

```bash
pnpm vitest run tests/config/releaseVersion.test.ts tests/config/whatsNewEntries.test.ts tests/lib/whatsNew.test.ts tests/components/WhatsNewNotice.test.tsx tests/components/NewLayoutDialog.test.tsx tests/lib/updater.test.ts tests/contexts/UpdateContext.test.tsx
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --test independent_release_settings
```

前端验证版本清单与本地锁文件一致、发布资料存在，以及更新提示和链接；Rust 目标单独验证设置序列化，确保旧版 `whatsNewSeenVersion` 与独立版 `independentWhatsNewSeenVersion` 分开保存。它不启动桌面、不读写真实配置，也不代表核心库的全部内部测试已运行。
