# 模块 04 深度审查报告：路由、代理与故障切换

- 审查日期：2026-12-06
- 分支：`decouple-core`
- 审查范围（对应 [module-map.md](../module-map.md) 模块 04）：
  - 前端模式与故障转移交互：`src/components/providers/mode/{ModeDialog,ModeTabs,RouteSettingsSheet,StackSettingsSheet,StackSubagentFields,SwitchModePanel}.tsx`、`src/components/proxy/AutoFailoverConfigPanel.tsx`、`src/hooks/{useModeActions,useProxyStatus,useGlobalProxy}.ts`、`src/lib/query/{proxy,failover}.ts`
  - Tauri 命令层：`src-tauri/src/commands/{proxy,failover,global_proxy}.rs`
  - Core 模式、路由、故障转移与 DAO：`crates/cc-switch-core/src/mode/{mod,controller,contract,state,current,stack,dsh,operation}.rs`、`mode/stack/pools.rs`、`services/{proxy,failover}.rs`、`services/failover/queue.rs`、`provider_routing.rs`、`coordination.rs`、`proxy_config.rs`、`model_names.rs`、`database/dao/{proxy,failover}.rs`
  - Core 代理运行时、转发、流式、安全与协议适配：`crates/cc-switch-core/src/proxy/{server,handlers,handler_config,handler_context,forwarder,response_processor,provider_router,circuit_breaker,failover_switch,http_client,hyper_client,upstream_guard,browser_guard,error,error_mapper,sse,session,content_encoding,codex_models_passthrough,codex_quota_protection,gemini_url}.rs`、`proxy/forwarder/{endpoint,headers,response_check,system_proxy}.rs`、`proxy/providers/{mod,adapter,auth,claude,codex,dsh,streaming,streaming_responses,streaming_codex_chat}.rs`
- 约束说明：本次仅输出分析文档，未修改任何产品或测试代码。

---

## 一、总体评价

模块 04 是整个仓库工程复杂度最高的子系统，涵盖双模式切换（直连 / 路由 / 聚合 Stack）、写前意图与崩溃前滚（`mode/operation.rs`）、本地 HTTP 代理服务器、熔断器状态机、多协议请求/响应转换、流式 SSE 帧解析与防自环/防浏览器跨站安全边界。整体架构在关键安全与一致性路径上投入很深：

- **亮点**：
  - `mode/operation.rs` 通过写前意图（`pending`）+ `published` 标记 + 哈希比对实现跨文件原子提交与崩溃前滚，有效避免了多文件写到一半导致的状态漂移。
  - `browser_guard.rs` 与 `upstream_guard.rs` 分别覆盖了跨站 `Origin` 拦截、DNS Rebinding `Host` 校验、LAN Token 常量时间校验与自身监听端口防回环。
  - `circuit_breaker.rs` 通过 `(round, in_flight)` 合并原子位 + `HalfOpenPermitGuard` RAII 归还，避免了 HalfOpen 探测名额泄漏与晚到请求污染新一轮状态；`content_encoding.rs` 和 `sse.rs` 也对压缩炸弹和超大事件做了有界截停。
- **主要短板**：
  - 原生 Anthropic 透传路径为了保 Header 大小写走自研 `hyper_client`，但该路径未接入系统代理环境变量且 SOCKS5 判定区分大小写，导致网络环境依赖系统代理时仅 Claude 原生请求失效。
  - 熔断恢复自动回切仍按可空的 `sort_index` 裸值比较而非队列排序位置，边界条件下静默失效。
  - 出站代理测试命令（`test_proxy_url`）与 `http_client` 的校验、脱敏和重定向策略脱节，对应前端 Hook 也未兼容 Tauri 字符串拒绝错误。
  - 聚合（Stack）模式请求热路径存在同步读盘与全量重算，配置写入缺少服务端边界校验，前端存在重复 Toast 与提示范围不一致。

---

## 二、已确认问题汇总（按严重程度排序）

共确认 **11 项问题**：`P0` 0 项、`P1` 2 项、`P2` 6 项、`P3` 3 项。

| 编号 | 级别 | 位置 | 问题摘要 |
|---|---|---|---|
| M04-01 | **P1** | `crates/cc-switch-core/src/proxy/forwarder.rs:2556-2617`、`hyper_client.rs:320-368,438-516` | Claude 原生透传路径走 `hyper_client` 时完全忽略系统代理环境变量，且 SOCKS5 判断大小写敏感 |
| M04-02 | **P1** | `src-tauri/src/commands/proxy.rs:472-531` | `reset_circuit_breaker` 按可空 `sort_index` 裸值比较优先级，队列中含 `None` 或同值项时静默跳过自动回切 |
| M04-03 | **P2** | `src-tauri/src/commands/global_proxy.rs:221-290` | `test_proxy_url` 绕过 `validate_proxy`、未禁用重定向、错误信息未脱敏，且 3 目标串行 10s 超时最坏阻塞 30s |
| M04-04 | **P2** | `crates/cc-switch-core/src/database/dao/proxy.rs:250-313`、`circuit_breaker.rs:14,314-339` | `update_proxy_config_for_app` 缺少服务端范围/NaN 校验且不补建缺失行，异常值可静默失效错误率熔断 |
| M04-05 | **P2** | `src/hooks/useGlobalProxy.ts:78-80,99-103` | `useTestProxy` / `useScanProxies` 直接取 `error.message`，Tauri 字符串 reject 时弹窗展示 `undefined` |
| M04-06 | **P2** | `src/components/proxy/AutoFailoverConfigPanel.tsx:85,176-200,365`、`src/lib/query/proxy.ts:345-368` | 保存/失败触发双重 Toast，且流式静默超时校验范围（0–600）与提示文案（60–600、0 禁用）矛盾 |
| M04-07 | **P2** | `crates/cc-switch-core/src/proxy/handlers.rs:213-249`、`mode/stack.rs:564-694` | Stack 请求热路径每次同步读盘 `live-state.json`、逐项查 SQLite 并重算模型池，未异步 offload 或缓存 |
| M04-08 | **P2** | `crates/cc-switch-core/src/proxy/handlers.rs:1726-1731` | `handle_codex_gemini_to_responses_transform` 未检查 `auto_failover_enabled`，关闭故障转移时仍强加非流式超时 |
| M04-09 | **P3** | `src-tauri/src/commands/proxy.rs:568-580` | `get_circuit_breaker_stats` 为恒返回 `Ok(None)` 的占位实现，底层 `ProviderRouter` 能力未接通 |
| M04-10 | **P3** | `src-tauri/src/commands/proxy.rs:115-126,395-402` | `switch_proxy_provider` 不刷新托盘，而 `set_proxy_route` 即使失败也无条件刷新托盘 |
| M04-11 | **P3** | `crates/cc-switch-core/src/proxy/handlers.rs:105-108,1136,2276` | HTTP `GET /status` 缺少 `uptime_seconds`/`active_targets` 派生值；DSH 转发错误文案硬编码为 Codex |

---

## 三、问题详述

### [M04-01] [P1] Claude 原生透传路径完全忽略系统代理环境变量，且 SOCKS5 判定区分大小写

- **位置**：
  - `crates/cc-switch-core/src/proxy/forwarder.rs:2556-2617`
  - `crates/cc-switch-core/src/proxy/hyper_client.rs:320-368, 438-516`
  - `crates/cc-switch-core/src/proxy/http_client.rs:137-154, 524-539`
- **具体表现**：
  1. `http_client.rs:528-539` 明确设计为：当用户未在 CC Switch 中显式填写全局代理（`proxy_url == None`）时，自动跟随系统代理环境变量（`HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`）。
  2. 但在 `forwarder.rs:2556-2617` 中，只有满足 `is_socks_proxy || !preserve_exact_header_case` 时才使用 `reqwest` 客户端；对于 **Claude 原生 Anthropic 格式**（`preserve_exact_header_case == true`）且未配置显式全局代理（`upstream_proxy_url == None`）的请求，会走 `else` 分支调用 `hyper_client::send_request(..., None)`。
  3. `hyper_client::send_raw_request` 在 `proxy_url` 为 `None` 时直接 `connect_direct(host, port)` 建立直连 TCP，即使回退到 `global_hyper_client()` 也没有系统代理支持。结果同一台机器上 Codex / Gemini / OpenAI 兼容转换路径均能正常通过系统代理出网，唯独 Claude 原生路由请求直接绕过系统代理导致超时或连接被拒。
  4. 此外，`forwarder.rs:2560-2563` 用大小写敏感的 `u.starts_with("socks5")` 判定 SOCKS5 代理；而 `http_client::parse_proxy` 使用 `url::Url::parse` 解析（自动将 scheme 规范为小写），允许用户输入 `SOCKS5://127.0.0.1:1080` 通过校验并保存。该值在转发时会漏判为非 SOCKS5，进而送入 `hyper_client::connect_via_proxy`，向 SOCKS5 代理发送 HTTP `CONNECT` 握手并必然失败。
- **潜在影响**：
  - 在依赖系统代理访问 Anthropic API 的网络环境中（国内/企业代理常见场景），用户即使系统代理正常且 Codex 路由可用，开启 Claude 路由后所有原生请求均会直接失败或超时。
  - 配置大写 `SOCKS5://` / `SOCKS5H://` 全局代理时，Claude 原生路由必定报 `Proxy CONNECT rejected` / 连接关闭错误。
- **现有测试未能拦截的原因**：
  - `forwarder.rs` 和 `hyper_client.rs` 的单测均直接连本机 `127.0.0.1` mock 服务或显式传入小写 `http://` 代理，未覆盖"无显式全局代理 + 存在 `HTTPS_PROXY` 环境变量 + Claude 原生转发"以及"大写 `SOCKS5://` 代理 URL"场景。

---

### [M04-02] [P1] `reset_circuit_breaker` 按可空 `sort_index` 裸值比较优先级，边界条件下静默跳过自动回切

- **位置**：`src-tauri/src/commands/proxy.rs:472-531`
- **具体表现**：
  1. `db.get_failover_queue(&app)` 的 SQL（`database/dao/failover.rs:43-44`）已经按确定优先级排序：`ORDER BY COALESCE(sort_index, 999999), id ASC`。
  2. 但 `reset_circuit_breaker` 在 483–495 行没有使用队列下标，而是分别取出 `item.sort_index` 并做 `if let (Some(restored), Some(current))` 和 `if restored < current` 比较：
     - 若恢复的供应商或当前活跃供应商中任意一方的 `sort_index` 为 `None`（新导入或未拖动排序的供应商常见状态），`if let (Some, Some)` 直接不成立，**静默跳过回切**。
     - 若两者 `sort_index` 相同（SQL 靠 `id ASC` 决定先后），`restored < current` 为 `false`，同样跳过回切。
  3. 同时，472–530 行在未持有 `mode::controller::lock_settled` 的情况下读取 `app_in_proxy`、`current_id` 和 `queue`，随后再异步触发 `request_failover_switch`，期间若并发修改队列或切换路由存在竞态窗口。
- **潜在影响**：
  - 用户在 UI 点击"重置熔断器"期望立即恢复更高优先级的备用/主力供应商时，若存在未显式拖拽排序（`sort_index = None`）或并列 `sort_index` 的队列成员，系统不会切回，流量继续停留在低优先级降级供应商上。
- **现有测试未能拦截的原因**：
  - `commands/proxy.rs` 缺少针对 `reset_circuit_breaker` 自动回切逻辑的集成测试；`provider_router.rs` 仅测试了显式设置不同 `sort_index = Some(1)/Some(2)` 的选路排序，未覆盖 `sort_index = None` 和并列值在命令层的回切判定。

---

### [M04-03] [P2] `test_proxy_url` 绕过 `validate_proxy`、未禁用重定向且错误信息未脱敏，最坏阻塞 30 秒

- **位置**：`src-tauri/src/commands/global_proxy.rs:221-290`
- **具体表现**：
  1. `save_and_apply_proxy` 在保存前会调用 `http_client::validate_proxy`（限定 scheme 仅允许 `http`/`https`/`socks5`/`socks5h`），但 `test_proxy_url`（229 行）绕过该校验，直接调用 `reqwest::Proxy::all(&url)`，可能导致"测试行为与保存校验不一致"。
  2. 231–236 行临时构建的 `reqwest::Client` 未设置 `.redirect(reqwest::redirect::Policy::none())`，若代理或中间人返回跨站重定向，客户端会自动跟随并把探测请求带往不可控目标。
  3. 274–276 行直接返回 `last_error.to_string()`，未使用 `without_url()` 或对潜在凭据进行脱敏；当代理 URL 含 `user:pass@` 且错误链带回代理 URI 时存在凭据外泄到前端 Toast/日志的风险。
  4. 240–270 行对 3 个外部端点（`httpbin.org`、`google.com`、`api.anthropic.com`）串行执行 `HEAD`，每个 10 秒超时；在不可达或丢包代理下会串行阻塞长达 30 秒，且 UI 无法取消。
- **潜在影响**：
  - 不可达代理测试卡顿 30 秒；测试与保存的 URL 校验规则不一致；极端情况下代理凭据可能经错误文本泄露。
- **现有测试未能拦截的原因**：
  - 仓库中无针对 `test_proxy_url` Rust 命令的单元测试；前端 `GlobalProxySettings.test.tsx` 直接 mock 了 `testProxyUrl` IPC 调用。

---

### [M04-04] [P2] `update_proxy_config_for_app` 缺少服务端范围校验且不补建缺失行

- **位置**：
  - `crates/cc-switch-core/src/database/dao/proxy.rs:250-313`
  - `crates/cc-switch-core/src/services/proxy.rs:119-151`
  - `crates/cc-switch-core/src/proxy/circuit_breaker.rs:14, 314-339`
- **具体表现**：
  1. `save_app_parameters` 与 `update_proxy_config_for_app` 直接将外部传入的 `AppProxyConfig` 写入 SQLite 并热更新到运行中 `CircuitBreaker`，没有任何服务端边界或 `is_finite()` 校验。
  2. `CircuitBreaker` 内部 `ErrorRateWindow` 固定容量 `ERROR_RATE_WINDOW_CAP = 100`。若通过 CLI、直接 IPC 或异常配置写入 `circuit_min_requests > 100`（如 150），`total >= config.min_requests as usize` 恒为 `false`，错误率熔断静默失效；若 `circuit_error_rate_threshold` 为 `NaN` 或 `> 1.0`，同样静默失效；若 `circuit_failure_threshold == 0` 或 `circuit_success_threshold == 0`，会导致单次失败/成功即触发非预期迁移。
  3. `update_proxy_config_for_app`（264–268 行）先执行 `SELECT auto_failover_enabled != 0 FROM proxy_config WHERE app_type = ?1`，但未先调用 `ensure_proxy_config_row_exists`（而同文件 180 行的 `set_pricing_model_source` 做了补建）。若旧库迁移或手动清理导致某个受支持应用（如 `dsh`）缺少 `proxy_config` 行，`get_proxy_config_for_app` 会返回默认配置让界面正常渲染，用户点击保存时却直接报 `QueryReturnedNoRows` 失败。
- **潜在影响**：
  - 非 GUI 调用方或受损配置可静默禁用错误率熔断；缺失默认行时读通写不通，无法保存超时与熔断参数。
- **现有测试未能拦截的原因**：
  - `circuit_breaker.rs` 的单测仅覆盖了合法参数（最大测到 `min_requests: 100`）；`dao/proxy.rs` 测试均在刚初始化完成的内存库上运行，未覆盖缺失行写入和非法参数拒绝。

---

### [M04-05] [P2] `useTestProxy` 与 `useScanProxies` 未兼容 Tauri 字符串拒绝错误

- **位置**：`src/hooks/useGlobalProxy.ts:78-80, 99-103`
- **具体表现**：
  - 同文件的 `useSetGlobalProxyUrl`（49–57 行）显式处理了 `error instanceof Error ? error.message : typeof error === "string" ? error : "Unknown error"`。
  - 但 `useTestProxy`（78–80 行）直接 `toast.error(error.message)`，`useScanProxies`（99–103 行）直接 `t("settings.globalProxy.scanFailed", { error: error.message })`。
  - Tauri `invoke` 在 Rust 命令返回 `Err(String)` 时 reject 的是原始 `string` 而非 `Error` 实例，访问 `error.message` 得到 `undefined`。
- **潜在影响**：
  - 当 `test_proxy_url` 返回 `Err("Proxy URL is empty")` / `Err("Invalid proxy URL: ...")` 或 `scan_local_proxies` 失败时，用户看到空白 Toast 或包含 `undefined` 的错误提示，无法得知具体失败原因。
- **现有测试未能拦截的原因**：
  - 前端测试中若 mock 抛错通常习惯 `mockRejectedValue(new Error("..."))`，而非模拟 Tauri 运行时实际抛出的原始字符串。

---

### [M04-06] [P2] `AutoFailoverConfigPanel` 触发双重 Toast 且流式静默超时校验范围与文案矛盾

- **位置**：
  - `src/components/proxy/AutoFailoverConfigPanel.tsx:85, 176-200, 365`
  - `src/lib/query/proxy.ts:345-368`
- **具体表现**：
  1. `useUpdateAppProxyConfig` 在 `onSuccess` 中调用 `toast.success(t("proxy.settings.toast.saved"))`，在 `onError` 中调用 `toast.error(t("proxy.settings.toast.saveFailed", ...))`。
  2. `AutoFailoverConfigPanel.handleSave` 调用 `await updateConfig.mutateAsync(...)` 后，在 192 行再次调用 `toast.success(t("proxy.autoFailover.configSaved"))`，在 `catch` 块 197 行再次调用 `toast.error(...)`。结果每次保存成功或失败都会同时弹出两条重复 Toast。
  3. 365 行提示文案与 `proxy_config.rs:23` 注释均写明"流式静默超时范围 60-600 秒，填 0 禁用"，但 85 行 `ranges.streamingIdleTimeout` 为 `{ min: 0, max: 600 }`，未拒绝 `1..59` 秒的过短超时值（例如填 5 秒也能通过校验并保存，容易在长思考模型停顿期间频繁误中断流式响应）。
- **潜在影响**：
  - 每次保存超时/熔断配置界面出现重复提示；用户误填 1–59 秒静默超时不会被拦截，导致流式响应在推理停顿期被误判超时断开。
- **现有测试未能拦截的原因**：
  - `tests/components/AutoFailoverConfigPanel.test.tsx:9-19` 直接 `vi.mock("@/lib/query/proxy")` 替换了 `useUpdateAppProxyConfig`，测试从未执行真实 Hook 的 `onSuccess`/`onError` 回调，也未测 `streamingIdleTimeout` 的边界校验。

---

### [M04-07] [P2] Stack 请求热路径每次同步读盘并全量查库重算模型池

- **位置**：
  - `crates/cc-switch-core/src/proxy/handlers.rs:213-249`
  - `crates/cc-switch-core/src/mode/stack.rs:564-694`
  - `crates/cc-switch-core/src/mode/state.rs:428-440`
- **具体表现**：
  - 在聚合（Stack）模式下，模型 ID 均为 `group/<model>`、`<account>/<model>` 或 `ccs-*` 格式，因此几乎**每一个**代理请求都会命中 `resolve_stack_target` → `stack::resolve` → `resolve_public`。
  - 每次调用都会在 Tokio async worker 线程上同步执行：
    1. 获取全局 `std::sync::Mutex`（`state_lock`）并同步 `fs::read` + `serde_json::from_slice` 读取整个 `live-state.json`；
    2. 调用 `members()` 遍历 `stack.members`，对每个成员同步加 SQLite `Mutex` 执行 `db.get_provider_by_id`；
    3. 调用 `model_pools()` 再次解析每个成员的 JSON/TOML 配置构造全部模型池，仅为了查出当前请求的那一个模型。
  - 上述同步磁盘 I/O 与数据库锁操作既未通过 `spawn_blocking` 移出异步执行器，也未基于 `route_revision` 或文件 mtime/revision 做只读缓存。
- **潜在影响**：
  - 高并发子代理（Codex multi-agent / Claude Code 并发工具调用）在 Stack 模式下会产生明显的锁竞争（`state_lock` + SQLite `conn` 锁）并阻塞 Tokio worker 线程，放大首字节延迟抖动。
- **现有测试未能拦截的原因**：
  - 现有测试聚焦单请求功能正确性，未对 Stack 模式高并发吞吐与 Tokio worker 阻塞做基准/压测。

---

### [M04-08] [P2] `handle_codex_gemini_to_responses_transform` 在关闭故障转移时仍强加非流式超时

- **位置**：`crates/cc-switch-core/src/proxy/handlers.rs:1726-1731`
- **具体表现**：
  - 代理层明确设计规则（`handler_context.rs:274-293`）：**故障转移关闭时，超时配置不生效（传入 `Duration::ZERO`）**。
  - `response_processor.rs:248-253` 以及 `handlers.rs:671-676`、`1568-1573`、`1820-1825` 均严格写成：
    `if ctx.app_config.auto_failover_enabled && ctx.app_config.non_streaming_timeout > 0`。
  - 但 `handle_codex_gemini_to_responses_transform`（1727 行）漏掉了 `ctx.app_config.auto_failover_enabled &&`，直接按 `ctx.app_config.non_streaming_timeout > 0` 启用超时。
- **潜在影响**：
  - 当用户关闭 Codex 自动故障转移（期望不做代理侧超时截断、交由客户端控制）并使用 Gemini Native 上游的非流式请求时，仍会被代理层的 `non_streaming_timeout` 提前截断，与其他协议路径行为不一致。
- **现有测试未能拦截的原因**：
  - Codex → Gemini 转换单测主要使用即时返回的 mock 响应，未测试"故障转移关闭 + 慢响应"下的超时豁免契约。

---

### [M04-09] [P3] `get_circuit_breaker_stats` 命令为占位实现，底层统计能力未接通

- **位置**：
  - `src-tauri/src/commands/proxy.rs:568-580`
  - `crates/cc-switch-core/src/proxy/provider_router.rs:309-324`
  - `src/lib/api/failover.ts:44-48`、`src/lib/query/failover.ts:70, 175`
- **具体表现**：
  - `ProviderRouter::get_circuit_breaker_stats` 已实现且被标记 `#[allow(dead_code)]`，前端 API 与缓存失效 key（`["circuitBreakerStats", ...]`）均已就位，但 `commands/proxy.rs:570-580` 的 `get_circuit_breaker_stats` 命令直接 `let _ = (state, provider_id, app_type); Ok(None)`。
- **潜在影响**：
  - 调用方无法获取运行中熔断器的实时状态（`Closed`/`Open`/`HalfOpen` 与成功/失败计数），且形成一处半死代码与误导性 IPC 契约。
- **现有测试未能拦截的原因**：
  - 无端到端测试校验 `get_circuit_breaker_stats` 在代理运行且发生失败后返回 `Some(CircuitBreakerStats)`。

---

### [M04-10] [P3] `switch_proxy_provider` 与 `set_proxy_route` 的托盘刷新逻辑不一致

- **位置**：`src-tauri/src/commands/proxy.rs:115-126, 395-402`
- **具体表现**：
  - `switch_proxy_provider`（395–402 行）切换代理路由后未调用 `crate::tray::refresh_tray_menu(&app_handle)`，托盘显示的当前代理目标会滞后。
  - `set_proxy_route`（122–125 行）在 `set_route` 返回 `Err` 时仍无条件调用 `refresh_tray_menu`，造成不必要的托盘重建。
- **潜在影响**：
  - 通过 `switch_proxy_provider` 热切路由后托盘菜单状态不同步；`set_proxy_route` 失败时触发无效托盘刷新。
- **现有测试未能拦截的原因**：
  - Tauri 命令层未对托盘刷新钩子的调用时机做断言。

---

### [M04-11] [P3] HTTP `GET /status` 缺少派生状态字段；DSH 错误文案硬编码为 Codex

- **位置**：
  - `crates/cc-switch-core/src/proxy/handlers.rs:105-108, 1018-1036, 1136, 2276`
  - 对比：`crates/cc-switch-core/src/proxy/server.rs:366-386`
- **具体表现**：
  1. `handlers::get_status` 直接返回 `state.status.read().await.clone()`，未像 `ProxyServer::get_status` 那样回填 `uptime_seconds` 和 `active_targets`，导致通过 HTTP `GET /status` 查询代理状态时运行时长恒为 0、活跃目标恒为空。
  2. `handle_dsh_responses` 复用 `handle_responses_for_app`，当转发失败时走 `build_codex_proxy_error_response` → `codex_proxy_error_json`，2276 行硬编码 `"CC Switch local proxy failed while handling Codex endpoint ..."`，对 DeepSeek Harness（DSH）请求输出了错误的客户端名称。
- **潜在影响**：
  - 外部脚本或 CLI 通过 HTTP `/status` 诊断代理状态时信息不完整；DSH 路由出错时日志与错误响应误导排障方向。
- **现有测试未能拦截的原因**：
  - `listener_ready` 仅断言 `status.running`、`status.port` 和 `status.address`，未检查 `uptime_seconds` / `active_targets`；DSH 转发错误路径未断言错误文案中的客户端标识。

---

## 四、已排除的疑点与未验证边界

### 已核实非缺陷项（排除）
- **`SwitchModePanel.tsx` 的 `rememberDefault` 缓存失效**：核实 `src/lib/query/proxy.ts:57-73` 后确认，`useAppMode` 与 `useProxyStack` 的 queryKey 分别为 `["providers", appType, "mode"]` 和 `["providers", appType, "stack"]`，均在 `["providers", app]` 前缀下，因此 `invalidateQueries({ queryKey: ["providers", app] })` 会正常使两者失效。
- **`services/failover/queue.rs:197-204` 的 `members.into_values()` 顺序**：核实 `database/dao/failover.rs:81-86` 确认其返回 `indexmap::IndexMap`，保持了 SQL 的确定排序。
- **`mode/controller.rs` 并发与崩溃恢复**：`lock_settled` + `operation::run` 的写前意图与 `published` 标记逻辑完整，启动接上失败时保留 `Mode::Proxy` 且置 `attached = false`（不会错误降级用户模式意图）。

### 验证边界声明
- **静态代码审查完成度**：已完整阅读模块 04 涉及的前端组件/Hooks/Query、Tauri 命令层、Core 模式控制/故障转移/DAO、代理服务器/转发器/安全守卫/流式引擎与协议适配核心代码。
- **动态测试未执行边界**：
  - 当前工作区缺少 `node_modules`（`Test-Path node_modules == False`），未运行 `pnpm test:unit` / `pnpm typecheck`。
  - 当前 Windows GNU 沙箱环境下 Rust 编译产出的测试 `.exe` 受 DLL 初始化限制（`0xc0000142`）无法直接拉起，未运行 `cargo test`。
  - 以上所有确认问题均基于源码精确逐行核对与控制流/数据流追踪得出，后续修复阶段需在完整测试环境中补齐回归用例并实测验证。
