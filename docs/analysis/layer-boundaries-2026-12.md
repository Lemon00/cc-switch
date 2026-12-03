# cc-switch 四层依赖与重构清单

基线：2026-12-02，`decouple-core` 分支，提交 `9bee126c`。**本轮只交付文档。** 下文的目标路径、检查命令和任务编号用于后续实施；未勾选不表示已经实现或通过测试。

> 2026-12-02 实施更新。R1–R8 和新增应用演练已完成。以下基线说明保留用于对照，勾选表示已经按实施记录验收。[逐项提交、实测结果与平台范围](layer-boundaries-2026-12-results.md)

**结论：保留现有三个 Rust crate，不新建 workspace 或“公共层”。** 两个宿主已经都依赖 core。要改的是宿主进入 core 的入口、桌面内部服务与命令的关系，以及前端绕过 IPC 封装的调用点。仅调整 Cargo 清单不能解决这些问题。

## 1. 允许的依赖方向

```text
前端（主窗口 / 托盘面板）── 类型化 IPC ──→ Tauri 适配层 ──┐
                                                       ├──→ core 用例 / 查询 → DAO、原生配置、网络
CLI（命令行 / TUI / 后台进程）──────────────────────────┘
```

箭头表示“谁需要知道谁的接口”，不是消息流向。core 可以调用自己定义的 `EventSink`；桌面的实现用 `AppHandle.emit` 送达前端，这是依赖倒置，不是 `core → Tauri → 前端` 的源码依赖。

| 层 | 可以做什么 | 不应做什么 |
| --- | --- | --- |
| core：`crates/cc-switch-core` | 拥有业务规则、查询、写入顺序、锁和补偿；定义宿主能力接口。SQLite、原生文件、代理和网络实现可留在本 crate。 | 引用 Tauri/CLI/React，持有窗口句柄，或让调用方自己组合 DAO 才能完成业务写入。 |
| Tauri：`src-tauri` | 装配 core；命令解析 IPC 参数、映射结果；桌面服务负责窗口、托盘、系统集成和事件投递。命令和托盘可以调用同一服务。 | 桌面服务回调 `commands::*`；把路由资格、写入时序或失败补偿写成某个 IPC 入口的私有逻辑。 |
| 前端：`src` | 组件 / hooks → 领域 API；缓存由 Query 层处理。主窗口用 `src/lib/api/`，托盘可保留独立轻量 `src/tray-panel/api.ts`。窗口、对话框、事件等 SDK 能力由明确的适配模块封装。 | 组件硬编码命令名、重复定义 IPC DTO，或者由视图实施唯一的业务校验。前端可提前提示，但不能代替 core 拒绝无效写入。 |
| CLI：`crates/cc-switch-cli` | 参数、输出、退出码、TUI、PID 和守护进程生命周期；装配并调用 core，不启动 GUI。 | 经过 Tauri/前端调用 core；为完成普通命令而自行修改持久化 JSON 字段、协调共享业务锁或编排 DAO 写入。 |

守住两条例外边界：宿主**装配入口**可以建库、建 `AppState`、注入 hooks；测试可以用 DAO 准备夹具。两者不等于生产命令可直写 DAO。迁移时区分“读取投影”“向已有 service 传 `&state.db`”和“自己加锁并写库”，优先消除第三种，不为每个 getter 新建一层转发。

## 2. 已核实的现状

| 编号 | 证据（相对仓库根目录） | 判断 |
| --- | --- | --- |
| A | [Tauri 清单](../../src-tauri/Cargo.toml)、[CLI 清单](../../crates/cc-switch-cli/Cargo.toml) 均显式依赖 [core](../../crates/cc-switch-core/Cargo.toml)；Tauri 的 `session-monitor` 转发给 core，CLI 关闭 core 默认 feature。 | 三个本地 crate 的直接依赖没有环。`src-tauri/src/lib.rs` 大量 `pub use cc_switch_core::…` 是兼容导出，不是 core 反向依赖；删除前要查集成测试和公开入口。 |
| B | [QuotaLines.tsx](../../src/components/quota/QuotaLines.tsx) 导入 `QuotaBreakdownRow`；[QuotaBreakdown.tsx](../../src/components/quota/QuotaBreakdown.tsx) 为 `TONE_TEXT` 又导入前者。 | 前端值导入环。按 `tsconfig.json` 解析 `src/` 下 442 个非测试、非声明 TS/TSX 文件的顶层静态 import/export，排除显式 type-only 边，得到一个非平凡强连通分量，即这两个文件。不含动态导入，不能据此断言所有运行时路径无环。 |
| C | core 的 [runtime_hooks.rs](../../crates/cc-switch-core/src/runtime_hooks.rs) 同时定义 `FailoverExecutor` 并创建 `StateFailoverExecutor`；[services/failover.rs](../../crates/cc-switch-core/src/services/failover.rs) 又导入前者的 trait 和请求类型。[events.rs](../../crates/cc-switch-core/src/events.rs) 还从 `runtime_hooks` 兼容导出 `FrontendHooks`，而后者导入 `events::EventSink`。 | core 内的模块引用环，不是 Cargo 环，也不是对象强引用泄漏。现有执行器用 `WeakAppState`，拆分时不能换回强引用。 |
| D | [commands/mcp.rs](../../src-tauri/src/commands/mcp.rs) 调 `services::mcp_connectivity`，而[该服务](../../src-tauri/src/services/mcp_connectivity.rs) 在非 Windows 路径从 `commands` 取登录 shell PATH 与 deadline。另有 [tray/usage_refresh.rs](../../src-tauri/src/tray/usage_refresh.rs) 直接调用四种配额/用量命令；[tray.rs](../../src-tauri/src/tray.rs) 借用命令层的 `PROFILE_LOCK` 和通知函数，而 [commands/profile.rs](../../src-tauri/src/commands/profile.rs) 又刷新托盘。 | 桌面内部在 `commands ↔ services/tray` 方向上互相知道实现。复用行为是对的，复用 IPC handler 是错的；只跑 Windows 检查会漏掉 PATH 的反向引用。 |
| E | [DeepLinkImportHost.tsx](../../src/components/DeepLinkImportHost.tsx) 直接 `invoke("peek_pending_deeplink")`，但 [deeplink.ts](../../src/lib/api/deeplink.ts) 已有类型化方法；[useTrayNavigation.ts](../../src/hooks/useTrayNavigation.ts) 和 [DatabaseUpgrade.tsx](../../src/components/DatabaseUpgrade.tsx) 也直接调用 IPC。 | 前端绕过本层 API，并非前端直接依赖 Rust crate。启动与恢复路径有意保持轻量；修复不能让入口通过聚合导出提前加载整个 UI。 |
| F | [commands/failover.rs](../../src-tauri/src/commands/failover.rs) 的 `set_auto_failover_enabled` 负责加锁、筛选队列、必要时补 P1、切换失败时移除刚补入的项，再写开关。 | 业务用例被桌面入口持有，其他宿主无法在不复制规则的前提下复用。 |
| G | [CLI 的 cmd_reasoning](../../crates/cc-switch-cli/src/main.rs) 直接读供应商、拼 `codexChatReasoning`、备份并保存；[TUI actions.rs](../../crates/cc-switch-cli/src/tui/actions.rs) 的 `DeleteRepo` 和 [form.rs](../../crates/cc-switch-cli/src/tui/form.rs) 的保存分支自行持锁、比较旧值并写库。 | 这是 CLI → core 的合法 crate 依赖，却绕过业务入口。并发编辑冲突、备份失败和“不写 live 文件”等行为要在移动前记录。 |

## 3. 逐项落地清单

每个编号单独交付；先固化旧行为，再迁调用方，最后收窄可见性。下表的文件或符号若尚不存在，均为拟新增，而非可直接运行的现有接口。

| 状态 / 顺序 | 改动与范围 | 完成条件 |
| --- | --- | --- |
| [x] R1 建立依赖检查 | 在 `scripts/` 增加可从根目录运行的 `pnpm check:layers`。分别检查 Cargo 本地依赖及 core/CLI 的桌面依赖、TS 静态值导入环和 SDK 导入位置、Rust 生产模块对命令层及已迁 DAO 写路径的引用。现存例外按“调用方 → 符号、原因、移除编号”登记，禁止只比总数或豁免整目录。 | 基线通过；用最小正反夹具证明反向依赖会失败、type-only 和测试夹具不会误报。输出文件及边；接入 PR 检查，不依赖 tag 发布任务。 |
| [x] R2 消除配额组件环（B） | 将 `TONE_TEXT` 等共享色调映射放到无组件依赖的同目录模块；两个组件从源模块导入，保留原渲染行为。 | R1 报告中该分量消失；`tests/components/QuotaLines.test.tsx` 验证展开行和色调呈现，必要时补断言。 |
| [x] R3 分开端口与装配（C） | 将 `FailoverRequest`、future、trait 与 hooks 数据结构放到不认识具体执行器的模块；构造 `StateFailoverExecutor` 放在 core 装配入口，GUI/CLI 各自传入 sink。先迁 `events::FrontendHooks` 等旧导入，再移除造成回边的 re-export。 | 定义端口的模块不再导入具体执行器或装配模块；GUI/CLI 都能装配。测试有状态执行、state 销毁后返回 `false`，以及无托盘的 CLI 仍能投递事件。 |
| [x] R4 切断桌面反向引用（D） | 分三批：① PATH/deadline 移至桌面工具模块；② 配额查询及缓存写回提取为桌面服务，IPC 和托盘都调用它；③ profile 锁与 apply 后通知由两入口共同调用，托盘渲染不反向依赖通知编排。 | 这三条链不再导入 `commands`（包括 OAuth 状态包装）；四种用量来源不丢失写回，单次操作不重复刷新；profile 两入口仍用同一把锁。Windows 验证托盘，Linux 或 macOS 验证登录 shell 路径。 |
| [x] R5 收拢前端 IPC（E） | 先让 `DeepLinkImportHost` 直接导入现有 `deeplinkApi`，再迁托盘导航和升级恢复。按 R1 清单处理其余直接调用；把事件订阅、窗口与插件能力列在窄适配入口中，不强制两个窗口共用一个重量级索引。 | 组件不持有命令字符串；命令名、参数大小写、事件名与载荷不变。验证冷启动“先订阅、再读取、展示后 ack”、卸载清理、升级失败恢复；主窗口与托盘仍能独立构建、打开。 |
| [x] R6 下沉故障转移用例（F） | 在 core 现有 failover/mode 服务中收拢启停、资格校验及队列写入；Tauri 只转换参数/错误、调用一次用例并通知界面。不要在命令与 core 各拿一次同一把锁。 | core 隔离测试覆盖非路由模式拒绝、空队列补 P1、P1 切换失败撤销新增项且不开启、关闭时保留队列；桌面命令不再编排这一串 DAO 调用，IPC 兼容。 |
| [x] R7 迁移 CLI/TUI 写入（G） | 分两批：`cmd_reasoning` 仅解析 flags 和打印，由 core 读取/校验/更新元数据并返回备份结果；Skill 仓库保存/删除改为 core 接受预期旧值，在同一把锁下比对并写入。PID、argv 与终端提示留在 CLI。 | 空参数只读；无效输入不备份也不写；保持现有备份失败警告后继续、只改元数据不写 live 的语义。并发旧表单不能覆盖新值、删仓库不卸载技能；CLI 输出和退出码保持兼容。 |
| [x] R8 清理并收紧（A–G） | 盘点剩余 `state.db`、`pub use`、跨模块调用，按装配、查询、测试或业务写入分类。余下业务写入逐用例迁移，不以改名隐藏回边；无使用方的旧入口再删或改 `pub(crate)`。对仍承诺兼容的对外导出注明保留理由。 | R1 无未解释例外，B–G 对应的违规边清零；代码、边界检查与[长期架构文档](../architecture.md)一致。记录尚未实测的平台，不以编译通过代替桌面验收。 |

R1 是 R2–R8 的前置项；R2 是验证检查有效的最小改动。R3/R4/R5 可独立回退；R6、R7 按用例分批提交，避免同时移动锁、改变写入策略和改 IPC。R8 最后做，以免先删兼容导出导致测试无法覆盖迁移前后的行为。

### 复审补充：分层与新增应用分别验收

**分层验收补三条，不作为本次已修复项：**

- **R1/R3：** 给“core 的端口定义模块不得引用具体 failover 执行器或装配模块”加一条反例测试。仅检查 Cargo 图、桌面命令及 DAO 调用不能防止这个环复发。
- **R6：** 除 P1 切换失败，还要分别模拟 P1 已切换但最终保存开关失败、队列补偿失败。记录路由、开关、队列及通知的实际结果，不把多个操作描述成原子事务；若改变恢复策略，另案处理。
- **R7：** `skill_state_write_guard` 是进程内锁，GUI 与 CLI 不共享；reasoning 目前从旧供应商对象发起整行保存。搬到 core 只消除重复编排，不保证跨进程不丢更新。若把“不覆盖并发更新”作为交付承诺，另项用 SQLite 条件写入或事务内比较来实现，并用两个独立连接交错操作，验证旧表单失败、reasoning 不覆盖其他字段；否则 R7 的并发验收仅限原有进程内范围。

**新增应用验收独立于 R1–R8：**

1. [x] **先量出基线。** 在不合入发行版的临时改动中，为 `AppType` 真正加入一个“仅支持供应商目录”的变体，记录 core、两个宿主、前端、存储与测试分别需改哪些文件及原因。只往 [JSON 夹具](../../tests/fixtures/app-capabilities.json) 加一行不能触发 Rust 穷举检查，也不是接入演练。
2. [x] **分清三种能力。** core 显式声明每个应用的业务能力；前端/CLI 分别声明自己开放的命令或入口；用户可见性和白名单只能收窄范围。复用现有前后端契约测试，不为能力查询引入启动时 IPC。特别保留 [CLI 通配符](../../crates/cc-switch-core/src/frontend_apps.rs) 仅选择 CLI 已实现应用的语义。
3. [x] **验收未启用的能力没有副作用。** 测试首次启动、旧库升级及手动全量同步。检查 [启动导入源](../../crates/cc-switch-core/src/startup.rs)、[MCP 同步](../../crates/cc-switch-core/src/services/mcp.rs)和 [Skills 同步入口](../../crates/cc-switch-core/src/services/provider/live.rs)，断言未声明能力的导入器/写入器未被调用，客户端文件不变；已完成的旧导入不重放。若新应用确需 MCP/Skills，再单独评估 `enabled_*` 列及旧库、备份恢复兼容，不预先改表。
4. [x] **用同一个变体复跑演练。** 编译三个 Rust crate 和前端，在隔离配置下验证桌面可管理供应商、CLI 默认拒绝、后台不触碰未支持的配置。对比第一步的必改清单，区分不可避免的客户端格式实现与已经消除的跨层重复修改，再判断接入是否确实更省事。

## 4. 验证与回退

以下是**实施阶段**的根目录命令；Rust 测试前按[测试指南](../testing.md)设置独立的 `CC_SWITCH_TEST_HOME`。`pnpm check:layers` 由 R1 提供。

```sh
pnpm typecheck
pnpm vitest run tests/config/appCapabilities.contract.test.ts
pnpm vitest run tests/components/QuotaLines.test.tsx tests/components/DeepLinkImportDialog.test.tsx tests/hooks/useTrayNavigation.test.tsx tests/components/DatabaseUpgrade.test.tsx
pnpm build:renderer
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --lib -- --test-threads=1
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --test provider_contract --test supported_apps -- --test-threads=1
cargo check --manifest-path crates/cc-switch-core/Cargo.toml --no-default-features
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- --test-threads=1
cargo test --locked --manifest-path src-tauri/Cargo.toml --test proxy_commands -- --test-threads=1
cargo test --locked --manifest-path crates/cc-switch-cli/Cargo.toml -- --test-threads=1
```

每项提交记录：移除哪条边、补了哪个行为测试、实际命令/平台/结果。GUI 手测至少包括冷启动深链接、托盘与主窗口查看同一份用量、切换 profile；CLI 在未运行桌面时验证读写与退出码。**回退单位是单个用例的提交**：保留原 IPC、CLI 和存储格式，必要时恢复旧适配入口；若必须改 schema、外部协议或失败策略，另开变更，不夹带在本轮分层重构中。
