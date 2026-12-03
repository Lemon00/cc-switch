# layer-boundaries-2026-12 审核报告

- **审核对象**：`docs/analysis/layer-boundaries-2026-12.md`（基线 `decouple-core` @ `9bee126c`）
- **审核方式**：核对文档基线与工作区实况；对 §2「已核实现状」A–G、§3 落地前提逐条抽样验证 `文件:行号` 与真实依赖关系；复核文档自述的量化数据。
- **审核日期**：2026-12-02
- **说明**：本文件为独立审核报告，未修改原分析文档。「可信」指与当前代码事实一致，不代表后续实施必然成功。

## 结论摘要

文档**证据扎实、可直接进入实施**：A–G 七条现状全部能在代码中定位到真实依据，`442` 这一量化数据也精确吻合。未发现与代码事实冲突或夸大结论。但作为实施计划，**§4 验证命令在本机不可直接照抄**，另有 3 项落地前提（CI 承载、前端 esbuild、core 测试环境）需先补齐。详见第四节。

## 一、基线与工作区核对

| 项目 | 文档声称 | 实测 | 结论 |
| --- | --- | --- | --- |
| 分支 | `decouple-core` | `decouple-core` | ✅ 一致 |
| HEAD | `9bee126c` | `9bee126c4ac1b426746ff1c61fa06df0041acaf8` | ✅ 一致 |
| 交付形态 | 本轮只交付文档 | `docs/analysis/` 为未跟踪新增；`docs/README.md`、`docs/architecture.md` 已修改 | ✅ 一致 |

## 二、「已核实现状」A–G 逐条核验

| 编号 | 文档判断 | 实测证据（仓库根相对路径:行号） | 结论 |
| --- | --- | --- | --- |
| A | 三 crate 直接依赖无环；`lib.rs` 的 `pub use` 是兼容导出 | 三个本地 crate 各有独立清单、互相依赖方向为宿主 → core；根目录**无** `Cargo.toml`（非 cargo workspace） | ✅ 一致 |
| B | `QuotaLines.tsx` ↔ `QuotaBreakdown.tsx` 值导入环 | `src/components/quota/QuotaLines.tsx:6` 值导入 `QuotaBreakdownRow`/`QuotaBreakdownChevron`；`src/components/quota/QuotaBreakdown.tsx:9` 值导入 `TONE_TEXT`（非 type-only） | ✅ 真值环 |
| C | core 内 `runtime_hooks` ↔ `services/failover` ↔ `events` 模块环 | `services/failover.rs:4` 导入 `runtime_hooks::{FailoverExecutor,FailoverFuture,FailoverRequest}` 并定义 `StateFailoverExecutor`；`runtime_hooks.rs:60` 又构造 `crate::services::failover::StateFailoverExecutor`；`events.rs:18` `pub use crate::runtime_hooks::FrontendHooks`，而 `runtime_hooks` 依赖 `events::EventSink` | ✅ 成立 |
| D | 桌面内 `commands` ↔ `services/tray` 互知 | `services/mcp_connectivity.rs:49,273` 引用 `crate::commands::{login_shell_path,CommandDeadline,merge_path_segments}`（`#[cfg(not(target_os="windows"))]`）；`tray/usage_refresh.rs:89-110` 调 `crate::commands::{CodexOAuthState,get_codex_oauth_quota,get_claude_account_quota,get_subscription_quota,queryProviderUsage}`；`tray.rs:2870,2905` 用 `crate::commands::PROFILE_LOCK`、`:2948` 用 `emit_profile_apply_events`；`commands/profile.rs:97` 用 `crate::tray::refresh_tray_menu` | ✅ 双向成立 |
| E | 前端绕过本层 API，非直接依赖 Rust crate | `src/components/DeepLinkImportHost.tsx:21` 直接 `invoke("peek_pending_deeplink")`（`deeplink.ts` 已有类型化方法） | ✅ 成立 |
| F | 故障转移业务用例被桌面入口持有 | `src-tauri/src/commands/failover.rs:202` `set_auto_failover_enabled` 内含 `lock_settled`、空队列补 P1（229-269）、P1 切换失败撤销新增项（299-311）、写开关（317-320） | ✅ 成立 |
| G | CLI/TUI 绕过业务入口直写 | `crates/cc-switch-cli/src/main.rs:1315` `cmd_reasoning` 直接 `get_provider_by_id`、拼 `codexChatReasoning`、备份并保存 | ✅ 成立 |

**小结**：A–G 全部命中真实代码，文档"证据链"可信度高，未发现凭空判定。

## 三、量化数据与前置假设抽检

| 文档数据/假设 | 实测 | 结论 |
| --- | --- | --- |
| `src/` 下 442 个非测试、非声明 TS/TSX | `git ls-files src` 过滤 `.test./.spec.`、`.d.ts` 后 = **442** | ✅ 精确一致 |
| 保留三 crate、不新建 workspace | 根目录无 `Cargo.toml`，三 crate 各自 `Cargo.toml` | ✅ 符合现状 |
| `check:layers` 需 R1 才能运行 | `scripts/` 无该脚本、`package.json` 无该 script | ✅ 确为拟新增 |

## 四、落地前提与风险（按严重度）

### 重要

1. **§4 的 cargo 命令未固定 target，本机照抄会链接失败**
   - 依据：`rust-toolchain.toml` 仅设 `channel = "1.95"`，未设 target；无 `.cargo/config.toml`；环境变量 `CARGO_BUILD_TARGET` 未设置；`target/` 下现有构建产物为 GNU 目标目录（`windows-gnu`）。
   - 影响：本机默认 MSVC 目标因 `link.exe` 非 MSVC 链接器无法链接（既有记录）。文档 §4 的 `cargo test/check --manifest-path ...` 均未带 `--target`，直接执行会失败。
   - 建议：§4 每条 cargo 命令补 `--target x86_64-pc-windows-gnu`，或在文档开头注明"本机需通过 `CARGO_BUILD_TARGET` 提供默认 target"。

2. **R1「接入 PR 检查」缺 CI 承载**
   - 依据：`.github/workflows/` 仅有 `release.yml`（tag 触发发布），无 `ci.yml` / PR 触发 workflow。
   - 影响：R1 的"接入 PR 检查，不依赖 tag 发布任务"在仓库内无挂载点。
   - 建议：将"新增 PR 触发 workflow"列为 R1 的显式子任务，否则该完成条件无法验证。

3. **§4 的 `pnpm vitest run ...` 在本机可能启动失败**
   - 依据：本机 `esbuild 0.21.5` 在 Node 22.14 下崩溃，vitest 默认拉起的旧版 esbuild 服务会启动失败（既有记录）。
   - 建议：文档注明需用新版 esbuild 二进制绕行，否则前端测试命令不可执行。

### 中等

4. **core `cargo test --lib` 在本机无法链接**
   - 依据：core 单元测试在本机报 `_gnu_exception_handler` 未定义（GNU 运行时链接器缺陷，既有记录），只能退化为 `cargo check --tests`。
   - 影响：§4 把 core 单元测试列为可执行项，本机实际无法运行，需区分"编译通过"与"运行通过"。
   - 建议：§4 为 core 测试补充"本机受限时以 `cargo check --tests` 替代"的说明。

5. **D 链路含非 Windows 分支，Windows 单机覆盖不到**
   - 依据：`services/mcp_connectivity.rs:49,273` 的反向引用位于 `#[cfg(not(target_os="windows"))]`。
   - 影响：本机 Windows 检查不到该反向引用；R4 的"Linux 或 macOS 验证登录 shell 路径"实际无可执行承载（与第 2 条同源）。
   - 建议：与第 2 条一并解决——CI 需覆盖 Linux/macOS 编译。

### 建议

6. **R1 自研分层脚本成本可能被低估**：需同时解析 Cargo 依赖图、TS 静态值导入图（排除 type-only、不计动态导入）、Rust 模块对命令层引用。文档要求"最小正反夹具"是对的，但未给实现路径。建议先用现成工具（`dependency-cruiser` / `cargo metadata` 等）交叉验证 B 环，再自研，降低漏判。

7. **前端环结论的表述边界建议保留**：§2 B 已限定"非测试非声明、排除 type-only、不含动态导入、不能断言运行时全无环"，属严谨；R1 可额外输出"动态导入是否引入运行时环"的备注，避免被误读为运行时无环。

8. **补充 A 与 R 的映射说明**：证据 A 是"无环"的正面确认，不产生整改项；R8 将其归入清理收尾合理。建议加一行映射，避免读者疑惑"为何没有 R 对应 A"。

## 五、方案设计评价

- **顺序合理**：R1 前置（先建检查）→ R2 最小验证 → R3/R4/R5 独立可回退 → R6/R7 按用例分批 → R8 收尾。同意该依赖顺序。
- **完成条件质量高**：多数 R 项含可验证证据（测试文件名、命令、行为用例），而非口号式验收。
- **回退设计合理**：以"单个用例提交"为回退单位、保留原 IPC/CLI/存储格式，风险可控。
- **尺度匹配**："允许改行为但须标注"落实到 R7 的并发/备份语义验收，符合本轮约定。

## 六、审核结论

1. 文档作为**分层解耦计划**，证据链完整、数据准确，可直接进入实施。
2. **实施前需补齐 4 项可执行性前提**：cargo 命令固定 GNU target、新增 PR CI workflow、前端 esbuild 绕行、core 测试环境降级说明。
3. 未发现文档与代码事实冲突，也未发现夸大结论；整体可信。

## 附：核对所用命令（可复跑）

```sh
git rev-parse --abbrev-ref HEAD && git log -1 --format='%H %s'
# 关键依赖关系（grep 关键词逐个核对 file:line）
git ls-files src | grep -E '\.(ts|tsx)$' | grep -vE '\.(test|spec)\.|\.d\.ts$' | wc -l   # → 442
ls Cargo.toml .github/workflows scripts         # 确认非 workspace / 仅 release.yml / 无分层脚本
ls target | grep -iE 'gnu|msvc|debug|release|x86_64'
```
