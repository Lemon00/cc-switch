# CC Switch 系统性代码审查报告（性能与功能）

- 审查日期：2026-12-02
- 审查范围：仓库全部产品源码（`src/` 前端、`src-tauri/src/` 桌面适配、`crates/cc-switch-core/src/` 核心、`crates/cc-switch-cli/src/` 独立 CLI），不含 `node_modules`、`target`、`dist`、`docs` 与测试夹具。
- 审查方式：从系统总入口（`main.tsx` / `lib.rs` / `main.rs` / `startup.rs`）逐层遍历 16 个模块；前端、后端各由一名子智能体深入，根代理负责桌面胶水层与整合。
- 结论：未发现 P0 级（数据丢失 / 崩溃 / 安全）问题；核心风险集中在「单一 SQLite 连接全局锁 + 长事务」引发的冻结窗口、以及「轮询 / 焦点失效 + 级联失效」构成的前端 IPC 与后端聚合查询风暴。整体风险为 **中（P1 若干，P2 为主）**。
- 未修改任何代码。

## 严重度定义

| 级别 | 定义 |
| --- | --- |
| P0 | 数据丢失 / 进程崩溃 / 安全漏洞 |
| P1 | 主要功能失效或严重性能退化（可感知的长时间卡死） |
| P2 | 一般缺陷 / 边缘场景 / 明显性能开销 |
| P3 | 轻微 / 改进建议 |

---

## 模块 01：启动、生命周期与导航外壳

### [模块 01] [P2] Codex 历史迁移整文件读入内存（性能）
- 文件：`src-tauri/src/codex_history_migration.rs:1164`；`crates/cc-switch-core/src/codex_rollout_file.rs:79-86`
- 问题描述：迁移逐文件 `read_to_string`（`.zst` 先整体解压到 `String`）再改写，路径是「读全量 → 改 → 写全量」，没有流式处理。
- 触发条件：老版本用户升级后的一次性 Codex 历史归桶迁移（含官方统一会话迁移）。
- 影响范围：大 rollout 文件（数十 MB 压缩 / 数百 MB 解压）时内存与 IO 峰值高；虽在 `spawn_blocking` 后台执行，不阻塞 UI，但峰值内存可达数百 MB。
- 严重程度：P2｜类别：性能

### [模块 01] [P3] 启动即后台拉取 models.dev 定价并全量失效用量缓存（性能）
- 文件：`src/main.tsx:175-192`
- 问题描述：每次启动后台下载/同步 models.dev 定价，成功后使所有本地用量统计查询失效重取；失败路径也失效 `MODELS_DEV_SYNC_CONFIG_QUERY_KEY`。
- 触发条件：每次应用启动（在线时）。
- 影响范围：启动期网络流量 + 用量查询级联刷新；离线时仅多一次失效。
- 严重程度：P3｜类别：性能

### [模块 01] [P3] 启动阶段配置迁移错误重试循环依赖用户交互（功能）
- 文件：`src-tauri/src/startup.rs:83-104, 215-239`
- 问题描述：`config.json` 损坏或 DB 迁移失败时，初始化 worker 在 `loop` 里弹系统对话框等待「重试/退出」，期间 `startup_ready` 未置位、主界面一直处于 loading；若用户无响应（无头/远端会话），启动永久挂起。
- 触发条件：旧 config.json 损坏、DB 迁移失败且用户不响应对话框。
- 影响范围：应用无法启动直到用户响应；`get_init_error` 前端等待该阶段结束。
- 严重程度：P3｜类别：功能

### [模块 01] [P3] 启动迁移前整库文件备份持连接锁（性能）
- 文件：`crates/cc-switch-core/src/database/mod.rs:264-278`
- 问题描述：DB 版本落后时 `Database::init` 在启动路径先做整库备份（快照复制）再迁移，备份期间持有全局连接锁。
- 触发条件：每次版本升级后的首次启动。
- 影响范围：大库升级首次启动窗口变长，用户看到「卡在启动」。
- 严重程度：P3｜类别：性能

## 模块 02：前端 API、Query 与共享状态

### [模块 02] [P2] 全局 `staleTime: 0` + `refetchOnWindowFocus: true` → 每次窗口聚焦触发 IPC 风暴（性能）
- 文件：`src/lib/query/queryClient.ts:10-11`；`src/lib/windowActivity.ts:14-24`
- 问题描述：默认查询永不过期，主窗口每次从终端/其他窗口切回时，所有挂载中的查询（`["settings"]`、`["providers",app]`、`["sessions"]`、用量统计）一起重新拉取；windowActivity 把「最小化→恢复」也当 focus 恢复处理。
- 触发条件：用户频繁切换窗口/焦点。
- 影响范围：每次聚焦多笔 IPC + 后端 DB/文件扫描；设置页、会话页、用量页同时打开时最严重。
- 严重程度：P2｜类别：性能

### [模块 02] [P2] `useProvidersQuery` 原生应用挂载/聚焦时双重 IPC 且互相取消（性能）
- 文件：`src/lib/query/queries.ts:61-99`
- 问题描述：挂载时 effect 先跑 `refresh()`（`refreshNativeProviderCatalog` → invalidate），同时 `useQuery` 的 queryFn（`getAll` + `getCurrent` 两笔）也在跑；native refresh 的 `invalidateProviderCaches` 会把在途的 queryFn 取消再重取，每次挂载/聚焦做 3~4 笔 IPC，其中一批被取消浪费。
- 触发条件：打开应用页 / 窗口聚焦（claude/codex/agy/dsh）。
- 影响范围：供应商页首帧与聚焦时的 IPC 开销；库大或目录慢时明显。
- 严重程度：P2｜类别：性能

### [模块 02] [P2] 代理运行期间供应商列表 10 秒轮询（原生/非原生双通道）（性能）
- 文件：`src/lib/query/queries.ts:81-83, 98`
- 问题描述：代理服务运行期间，只要 `useProvidersQuery` 挂载就每 10 秒一次 `refresh`（原生会重扫客户端目录）+ 列表重取。
- 触发条件：代理/路由运行中。
- 影响范围：常驻 IPC；后台对 config.toml/settings.json 的 10s 重扫在文件多时产生磁盘 IO。
- 严重程度：P2｜类别：性能

### [模块 02] [P2] `useUsageQuery` 后台继续轮询远端额度接口（性能）
- 文件：`src/lib/query/queries.ts:264-265`（`refetchIntervalInBackground: true`）
- 问题描述：用量脚本查询在窗口隐藏/最小化时仍按 `autoQueryInterval` 继续发网络请求；每个启用用量查询的供应商卡都挂一个该查询（`UsageFooter.tsx:105-114`），多个供应商叠加。
- 触发条件：用户配置了用量脚本且窗口最小化。
- 影响范围：后台网络流量、第三方接口被持续轮询。
- 严重程度：P2｜类别：性能

### [模块 02] [P3] `useUsageQuery` 渲染期写 ref（`lastGoodRef.current.snap`）（功能）
- 文件：`src/lib/query/queries.ts:284-310`
- 问题描述：渲染过程中同步写入 `lastGoodRef`，与 React 并发渲染建议冲突；同帧多次渲染时快照判定可能不一致。
- 触发条件：每次用量查询数据/错误状态变化。
- 影响范围：极低，属渲染期副作用模式。
- 严重程度：P3｜类别：功能

## 模块 03：供应商、预设与配置档案

### [模块 03] [P2] 供应商切换多文件写 + DB 写非原子（功能）
- 文件：`crates/cc-switch-core/src/services/provider/mod.rs`（switch/refresh 路径）
- 问题描述：切换会同时改写客户端原生配置（`.claude.json` / `config.toml` / `auth.json` 等多个文件）和 DB（`providers.is_current`、settings）；这些写之间没有单事务，进程在写文件与写 DB 之间崩溃会留下「客户端指向 A、DB 记 B」的窗口。`mode/operation.rs` 有恢复协议，但只在下一次运行时补。
- 触发条件：切换中途崩溃/断电。
- 影响范围：重启后客户端与 CC Switch 记录不一致，需要恢复协议兜底（有恢复机制，风险有限）。
- 严重程度：P2｜类别：功能

### [模块 03] [P3] OpenCode 表单每次按键全量 JSON.parse/stringify 配置（性能）
- 文件：`src/components/providers/forms/hooks/useOpencodeFormState.ts:88-98`
- 问题描述：每个字段回调都 `JSON.parse(getSettingsConfig())` + `JSON.stringify(config, null, 2)` 整份配置；模型多/配置大时每键重序列化，且所有字段改动集中到同一份配置字符串。
- 触发条件：编辑 OpenCode 供应商表单。
- 影响范围：输入延迟；大配置卡顿。
- 严重程度：P3｜类别：性能

## 模块 04：路由、代理与故障切换

### [模块 04] [P2] 代理服务状态 2 秒轮询常驻（性能）
- 文件：`src/lib/query/proxy.ts:25`（`refetchInterval: (query) => (query.state.data?.running ? 2000 : false)`）
- 问题描述：代理运行期间每 2 秒一笔 `get_proxy_status` IPC，只要 `useProxyStatus` 挂载（App 根部）就常驻，包括停在设置/用量页时。
- 触发条件：代理服务运行中。
- 影响范围：恒定 ~0.5 次/秒 IPC；与协调锁/其他 DB 操作可能争用。
- 严重程度：P2｜类别：性能

### [模块 04] [P3] 非流式成功响应整包缓冲（即使未开故障转移）（性能）
- 文件：`crates/cc-switch-core/src/proxy/forwarder.rs:2601-2614`（`prepare_success_response_for_failover`）
- 问题描述：只要 `non_streaming_timeout` 非 0（默认 600s），每个非流式成功响应都 `bytes_with_limit(MAX_RESPONSE_BODY_BYTES)` 全量读入内存后才转发；上限存在但每并发请求都占一份内存。
- 触发条件：非流式请求（image gen 大 base64、长 JSON 回复）。
- 影响范围：高并发时内存峰值上升；响应延迟多一次全读。
- 严重程度：P3｜类别：性能

### [模块 04] [P3] accept 后 30s peek 占用连接额度（性能）
- 文件：`crates/cc-switch-core/src/proxy/server.rs:222-242`
- 问题描述：每个新连接先 `stream.peek()` 最多 30s 才交给 hyper；期间占用 256 个并发许可之一。连接后不立即发数据的客户端可把许可占满，使新连接被拒。
- 触发条件：慢速/空闲客户端、本地工具连接复用。
- 影响范围：极端情况下新请求被临时拒绝（有界慢速资源耗尽）。
- 严重程度：P3｜类别：性能

### [模块 04] [P3] 错误响应体多次整体复制/解压（性能）
- 文件：`crates/cc-switch-core/src/proxy/forwarder.rs:2542-2557`
- 问题描述：上游错误体先 `raw.to_vec()` 一次，解压后再 `raw.to_vec()` 一次，`String::from_utf8` 再分配一次；失败路径对每个错误请求多份整包内存。
- 触发条件：上游 4xx/5xx 频繁时。
- 影响范围：内存与延迟轻微上升。
- 严重程度：P3｜类别：性能

## 模块 05：MCP 管理与连通性

### [模块 05] [P2] MCP 跨应用写计划的补偿依赖各适配器（功能，待核实）
- 文件：`crates/cc-switch-core/src/services/mcp/commit.rs:81-108`（`execute_steps`）
- 问题描述：计划按固定顺序（Agy→Dsh→其余持久化应用）逐步写原生文件，DB commit 放在最后；若中段某步失败，已完成的原生文件写入的撤销完全依赖各适配器自身的补偿逻辑，`McpWritePlan` 不负责回滚。
- 触发条件：批量 enable/delete 时某应用原生写入失败（文件只读、权限、进程占用）。
- 影响范围：若某适配器补偿不完整，会出现部分应用已改、部分未改的不一致状态（待核实各适配器补偿覆盖面）。
- 严重程度：P2｜类别：功能

### [模块 05] [P3] 每次单元格切换/删除都整表失效 `["mcp","all"]`（性能）
- 文件：`src/hooks/useMcp.ts:96-134`
- 问题描述：`useToggleMcpApp`/`useDeleteMcpServer`/`useImportMcpFromApps` 的 onSettled 全部 `invalidateQueriesAfterChange(["mcp","all"])`；批量开关时每步一次整表重取（虽有 cancel 合并）。
- 触发条件：在 MCP 矩阵里连续勾选。
- 影响范围：服务器多时逐格重取整表；后端每次读库。
- 严重程度：P3｜类别：性能

## 模块 06：Skills 管理与存储

### [模块 06] [P3] 卸载备份整目录复制 + 每次操作全目录哈希（性能）
- 文件：`crates/cc-switch-core/src/services/skill.rs:3698-3752`（`create_uninstall_backup_excluding`）、`:150/:2024`（`compute_dir_hash`）
- 问题描述：卸载时整目录递归复制进 `skill-backups`，安装/更新/恢复都做 `compute_dir_hash` 全目录递归读；含 node_modules 等大目录的 skill 代价可观，且每个备份一份完整副本。
- 触发条件：安装/更新/卸载大 skill。
- 影响范围：慢、磁盘与 IO 峰值；备份目录只按数量清理。
- 严重程度：P3｜类别：性能

### [模块 06] [P3] `useInstalledSkills` `staleTime: Infinity` 不感知外部/其它窗口变化（功能，待核实）
- 文件：`src/hooks/useSkills.ts:37-43`
- 问题描述：已安装列表永不过期，仅在 mutation 失效或 `refreshLocalMetadata` 返回 >0 时刷新；用户手动删除 SSOT 目录或托盘侧安装后，主窗口列表不更新。
- 触发条件：外部改动 skills 目录。
- 影响范围：列表显示过期状态（待核实后端是否有推送事件兜底）。
- 严重程度：P3｜类别：功能

## 模块 07：提示词、工作区与记忆

### [模块 07] [P3] 每次保存/启用/删除后全量重读快照（性能）
- 文件：`src/hooks/usePromptActions.ts:114-115, 149-150, 174-175, 231`
- 问题描述：每个写操作在乐观更新之外再调 `reload()` → 整份 `getSnapshot`（列表+文件内容）重读；连续操作时读写翻倍。
- 触发条件：提示词页连续编辑/开关。
- 影响范围：每步多一笔 IPC；文件多时明显。
- 严重程度：P3｜类别：性能

## 模块 08：会话管理与阅读器

### [模块 08] [P2] 阅读页打开时每次窗口聚焦都会整份重流会话（性能）
- 文件：`src/lib/query/sessions.ts:305`（`useSessionTranscript` `staleTime: 30 * 1000`）+ `queryClient.ts:10-11`（聚焦重取）
- 问题描述：会话阅读超过 30 秒后，窗口每次聚焦都会重新走 `stream_session_messages`，从磁盘整份重读/重解析大会话。
- 触发条件：大会话（MB 级）开着阅读页，频繁切换窗口。
- 影响范围：大会话聚焦时卡顿、IPC 与后端解析重复。
- 严重程度：P2｜类别：性能

### [模块 08] [P2] `useBlockContent` 每次「加载更多」把已加载文本全量重扫一遍（性能）
- 文件：`src/lib/query/sessions.ts:357-368`（`getNextPageParam` 中 `for (const _character of page.text) loaded += 1`）
- 问题描述：为统计 Unicode 码点数，每次翻页都对所有已加载页（最多 2MB 字符）逐字符迭代，翻第 n 页时总开销 ≈ O(n·pageSize)；全部在主线程。
- 触发条件：展开大工具输出并点「加载更多」。
- 影响范围：大块内容加载时 UI 停顿。
- 严重程度：P2｜类别：性能

### [模块 08] [P2] 流式每批都全量重建 turn 结构（性能）
- 文件：`src/components/sessions/reader/SessionReader.tsx:203-207`（`useDeferredValue(transcript.messages)` → `useMemo(buildTurns)`）
- 问题描述：每次流式批量到达（首屏分块），`buildTurns`/`groupMessages`/`locateFinal` 对全部已加载消息重跑；虽有 deferred 降优先级，超大会话累积重建次数多。
- 触发条件：读取大会话的首屏流式加载。
- 影响范围：滚动/点击期间低优先级重建仍占用主线程。
- 严重程度：P2｜类别：性能

### [模块 08] [P2] 会话列表每次聚焦重扫 + 30 秒过期（性能）
- 文件：`src/lib/query/queries.ts:326-331`（`useSessionsQuery` `staleTime: 30s`）
- 问题描述：会话列表（可能几千个会话）每 30 秒过期、每次窗口聚焦整表重扫目录。
- 触发条件：会话页打开 + 窗口切换。
- 影响范围：列表 IPC 与磁盘扫描。
- 严重程度：P2｜类别：性能

### [模块 08] [P3] 流式分块累积 `slice(0, start)` 整段拷贝（性能）
- 文件：`src/lib/query/sessions.ts:103-105`
- 问题描述：每个 messages chunk 都 `state.messages.slice(0, chunk.start)` 再 push，总成本 O(n²/chunkSize)；超大会话（上万条消息）逐批到达时主线程重复拷贝。
- 触发条件：读取上万条消息的超大会话。
- 影响范围：首屏流式加载变慢。
- 严重程度：P3｜类别：性能

### [模块 08] [P3] Claude 会话扫描每文件多次打开（性能）
- 文件：`crates/cc-switch-core/src/session_manager/providers/claude.rs:102-139`
- 问题描述：`scan_session_file` 对每个会话文件先 `read_head_tail_lines`（打开一次），又调用 `last_relocated_cwd`（再打开并 seek 读 64KiB 尾）；数千会话扫描时每文件 2-3 次打开。
- 触发条件：每次打开会话页触发全量扫描。
- 影响范围：大会话目录下扫描 I/O 明显（多 provider 并行缓解）。
- 严重程度：P3｜类别：性能

### [模块 08] [P3] DSH 会话整文件读入内存（性能）
- 文件：`crates/cc-switch-core/src/session_manager/providers/dsh.rs:38-67`
- 问题描述：读取会话时 `read_to_end` 把整个文件（或整条 zstd 流解压）加载进内存再解析；超大 DSH 会话可占数百 MB，仅靠 96MB LRU 缓存兜底（缓存会因此驱逐其他会话）。
- 触发条件：打开大的 DSH 会话。
- 影响范围：峰值内存高、首次打开慢。
- 严重程度：P3｜类别：性能

### [模块 08] [P3] OpenCode 会话按消息逐文件读取（性能）
- 文件：`crates/cc-switch-core/src/session_manager/providers/opencode.rs:605/891/965`
- 问题描述：OpenCode 每条消息一个 JSON 文件，`load_messages` 逐文件 `read_to_string`，长会话等于 N 次小文件读。
- 触发条件：打开长 OpenCode 会话。
- 影响范围：慢、系统调用多（有缓存缓解）。
- 严重程度：P3｜类别：性能

### [模块 08] [P3] `flash` 定时器未在卸载时清理（功能）
- 文件：`src/components/sessions/reader/SessionReader.tsx:276-282`
- 问题描述：`window.setTimeout` 卸载后仍可能在已卸载组件上 `setFlashKey`。
- 触发条件：点击目录跳转后 2 秒内关闭阅读页。
- 影响范围：卸载后 setState（React 18 无告警，属轻微泄漏模式）。
- 严重程度：P3｜类别：功能

## 模块 09：用量、配额与定价

### [模块 09] [P2] 用量成本回填把全部零成本行加载进内存（性能）
- 文件：`crates/cc-switch-core/src/database/usage.rs:2385-2406`（`backfill_missing_usage_costs_on_conn`）
- 问题描述：`WHERE CAST(total_cost_usd AS REAL) <= 0 AND (token 计数>0)` 是非 sargable 整表扫描，且 `rows.collect::<Result<Vec<_>,_>>()` 把所有命中行一次性放进 Vec，再在单个事务里逐条 UPDATE。
- 触发条件：启动序列每次导入/刷新定价后调用。
- 影响范围：命中行多时内存峰值高、事务长、持锁久；大库上加剧启动/更新卡顿。
- 严重程度：P2｜类别：性能

### [模块 09] [P2] 供应商限额查询吞错 + 日期函数非 sargable（功能/性能）
- 文件：`crates/cc-switch-core/src/database/usage.rs:2301-2336`（`check_provider_limits`）
- 问题描述：日/月用量两条查询都 `unwrap_or(0.0)`，DB 错误被静默当成「用量为 0」；同时 `date(datetime(created_at,...))` / `strftime('%Y-%m',…)` 使 `created_at` 索引失效，每次限额检查都对明细表全表扫描。
- 触发条件：代理每次请求前的限额检查（quota 保护热路径）。
- 影响范围：DB 出错时限额判定 fail-open（永远不会超限）且 UI 显示 $0；高频扫描拖慢代理。
- 严重程度：P2｜类别：功能

### [模块 09] [P2] 去重策略选择先做一次全窗计数扫描（性能）
- 文件：`crates/cc-switch-core/src/database/usage.rs:808-833`（`effective_usage_log_filter_for_range`）
- 问题描述：每个汇总/趋势/日志查询在执行主查询前，先跑一条 `SUM(CASE …)` 统计整个时间窗口内 proxy vs session 行数以决定去重写法；该扫描没有索引帮助，且在主查询之外多一次全窗读。
- 触发条件：任意 dashboard / 趋势 / 日志查询（热路径）。
- 影响范围：大日志库上每次查询 I/O 近似翻倍。
- 严重程度：P2｜类别：性能

### [模块 09] [P2] `useMinuteTicker` 每 30 秒重渲染整个用量页（性能）
- 文件：`src/components/usage/UsageDashboard.tsx:118-125` + `:318`
- 问题描述：仅为了「N 分钟前同步」文案，每 30 秒对整棵 Dashboard 树（Hero、趋势图、热力图、明细表、筛选栏）全量渲染；recharts 每 30s 重跑。
- 触发条件：用量页打开期间。
- 影响范围：常驻 30s 周期重渲染；大表格/图表卡顿。
- 严重程度：P2｜类别：性能

### [模块 09] [P2] `usage-log-recorded` 事件批量级联刷新全部统计查询（性能）
- 文件：`src/hooks/useUsageEventBridge.ts:30-38` + `src/lib/query/usageKeys.ts:145-155`
- 问题描述：后端 200ms 防抖合并后每次事件批量到达，`all-time-summary`、`summary`、`summary-by-app`、`trends`、`providerStats`、`modelStats`、`logs(0)` 一起失效重取——代理繁忙时高频级联 DB 聚合查询。
- 触发条件：代理流量大、用量页打开。
- 影响范围：后端 DB 被反复聚合查询；UI 频繁 fetch。
- 严重程度：P2｜类别：性能

### [模块 09] [P2] 滚动时间范围每 60 秒全量失效重取（性能）
- 文件：`src/hooks/useUsageAutoRefresh.ts:79-87`（`ROLLING_RANGE_REFRESH_MS = 60000`）
- 问题描述：只要选「今天/7d/30d」等滚动范围，用量页每分钟失效全部本地统计查询；与 30s ticker、事件桥叠加，页面打开期间持续高频重取。
- 触发条件：用量页使用预设时间范围。
- 影响范围：持续 DB 聚合 + IPC。
- 严重程度：P2｜类别：性能

### [模块 09] [P2] 会话日志导入用长事务持锁（性能）
- 文件：`crates/cc-switch-core/src/services/session_usage_codex.rs:2070, 2450`（`unchecked_transaction`）
- 问题描述：Codex rollout 导入器在单个事务里逐事件 INSERT 整批记录（每行还伴随去重查询），事务期间持有全局连接 Mutex。
- 触发条件：session-monitor 门控下的会话用量导入/重扫大 rollout 文件。
- 影响范围：导入大会话期间所有 DB 命令卡顿。
- 严重程度：P2｜类别：性能

### [模块 09] [P3] 请求日志 COUNT 在无界时间范围上全扫（性能）
- 文件：`crates/cc-switch-core/src/database/usage.rs:2161-2189`
- 问题描述：`get_request_logs` 的 `SELECT COUNT(*)` 带 LEFT JOIN + 去重条件，在缓存未命中（TTL 60s / 条件变化）时对「全部」无界范围整表计数。
- 触发条件：用户切到「全部」时间范围并刷新筛选。
- 影响范围：大库上偶发秒级延迟；LogCountCache 部分缓解。
- 严重程度：P3｜类别：性能

### [模块 09] [P3] 费用用 f64 累加，大额汇总有精度损失（功能）
- 文件：`crates/cc-switch-core/src/database/usage.rs:1257/1266/1290-1317`（`SUM(CAST(total_cost_usd AS REAL))`）
- 问题描述：成本以 TEXT 十进制存储，但汇总统一转 REAL（f64）累加，最后 `format!("{:.6}")`；大额/多行累计下出现浮点舍入误差。
- 触发条件：长周期、大请求量汇总。
- 影响范围：报表金额与明细逐条相加不一致（分毫级）。
- 严重程度：P3｜类别：功能

### [模块 09] [P3] 统计查询默认 30 秒轮询（性能）
- 文件：`src/lib/query/usage.ts:20`（`DEFAULT_REFETCH_INTERVAL_MS = 30000`）
- 问题描述：未显式传 `refetchInterval: false` 的消费者（如 `useSessionUsageSummary`）默认每 30s 轮询；调用点分散，易漏传。
- 触发条件：阅读页/用量组件挂载。
- 影响范围：额外 30s 周期 IPC/DB 查询。
- 严重程度：P3｜类别：性能

### [模块 09] [P3] 自定义时间范围不校验 start>end（功能）
- 文件：`src/lib/usageRange.ts:52-60`
- 问题描述：`custom` 下若起止日期颠倒（日期选择器允许），直接透传后端查询返回空或异常，无前端提示。
- 触发条件：日历选择起>止。
- 影响范围：空数据显示「无数据」。
- 严重程度：P3｜类别：功能

## 模块 10：授权与账号管理

### [模块 10] [P3] 授权刷新与托盘用量刷新的并发由细粒度锁保证，但失败回退路径覆盖面不一（功能，待核实）
- 文件：`crates/cc-switch-core/src/store.rs:18-20`（CodexOAuthManager 细粒度锁注释）、`src-tauri/src/tray/usage_refresh.rs:66-124`
- 问题描述：托盘悬停会对每个可见应用的在用供应商发远程额度查询（10s 节流），脚本型供应商每次查询等于启一个脚本进程（并发上限 4）；授权刷新路径各自持有内部锁，无全局并发上限。
- 触发条件：频繁进出托盘/面板，或账号配额刷新与登录并发。
- 影响范围：挂起/网络抖动时脚本进程与 HTTP 并发；节流与并发上限已缓解，属边缘场景。
- 严重程度：P3｜类别：性能

## 模块 11：设置、导入导出与云同步

### [模块 11] [P2] 快照全内存构建 + 全局同步锁期间上传（性能）
- 文件：`crates/cc-switch-core/src/services/sync_protocol.rs:264-330`（`build_local_snapshot`）
- 问题描述：`db_sql` 与 `skills_zip` 都整体在内存里（上限各 512MB），并在持 `sync_mutex()` 期间由 `webdav_sync.rs:82`/`s3_sync.rs:62` 上传；一个大型快照从构建到上传结束锁住两个后端的所有同步。
- 触发条件：手动/自动同步、库大或 skills 大。
- 影响范围：内存峰值可达数百 MB；另一后端同步排队直到超时阈值。
- 严重程度：P2｜类别：性能

### [模块 11] [P3] 自动同步非重试错误后依赖下一次变更触发（功能）
- 文件：`crates/cc-switch-core/src/services/auto_sync.rs:360-380`（`run_worker_loop`）
- 问题描述：上传返回非 `RetryableSync` 错误（如 Conflict）时既不重试也不清 pending 标记，worker 回到 `rx.recv()` 挂起；pending 标记文件一直留在磁盘，直到下一次 DB 变更或重启才再次尝试。
- 触发条件：远端并发修改导致冲突、或一次性的配置错误。
- 影响范围：用户以为「改了配置会自动同步」，实际静默搁置到下次变更。
- 严重程度：P3｜类别：功能

### [模块 11] [P3] 自动同步把含凭据的整库 SQL 上传到远端（功能/安全提醒）
- 文件：`crates/cc-switch-core/src/services/sync_protocol.rs:270-272` + `backup.rs:187-190`
- 问题描述：导出的 `db.sql` 包含 providers 的 API key / auth 字段（`export_sql_string_for_sync` 只跳过日志类表，凭据表保留），随每次同步明文存到用户配置的 WebDAV/S3。
- 触发条件：启用自动同步且供应商含 key。
- 影响范围：若远端是第三方托管或账号泄露，凭据随快照外泄（属设计行为，建议提醒/加密）。
- 严重程度：P3｜类别：功能

### [模块 11] [P3] `saveSettings` 用 JSON.stringify 全量 diff 设置对象（性能）
- 文件：`src/hooks/useSettings.ts:302-309`
- 问题描述：保存时把整个 Settings（含目录覆盖、同步配置、可能的大字段）序列化两次做字段 diff。
- 触发条件：设置页手动保存。
- 影响范围：单次保存 CPU 峰值。
- 严重程度：P3｜类别：性能

## 模块 12：CLI、工具发现与进程生命周期

### [模块 12] [P3] CLI 每次命令新建 OS 线程 + current-thread runtime（性能）
- 文件：`crates/cc-switch-core/src/lib.rs:63-78`（`block_on`）
- 问题描述：每条 CLI 命令的异步部分都 `std::thread::scope` 起一个新线程 + 新 tokio runtime `block_on`；每条命令付出线程创建/销毁 + runtime 初始化开销。
- 触发条件：每个 CLI 子命令（provider switch、mode 等）。
- 影响范围：CLI 启动毫秒级额外开销（可接受）。
- 严重程度：P3｜类别：性能

### [模块 12] [P3] 代理守护进程就绪探测轮询读文件（功能边界）
- 文件：`crates/cc-switch-cli/src/main.rs:426-459`（`wait_for_daemon_ready`）
- 问题描述：就绪探测在 15s 超时内轮询 `ready_path` 文件；若守护进程启动慢（大库打开/迁移），超时即 `child.kill()`，CLI 报失败但客户端可能已部分接上代理。
- 触发条件：大库/慢盘环境下 `proxy enable`。
- 影响范围：CLI 误报失败，用户重试可能重复拉进程（pid 文件已清理，风险有限）。
- 严重程度：P3｜类别：功能

## 模块 13：托盘、深链接与平台集成

### [模块 13] [P3] 托盘悬停触发并发远程用量查询/脚本进程（性能）
- 文件：`src-tauri/src/tray/usage_refresh.rs:66-124`（`refresh_all_usage_in_tray`）、`:218-221`（`buffer_unordered(4)`）
- 问题描述：每次托盘悬停对每个可见应用的在用供应商发一个远程额度查询（10s 节流），面板弹出时对未缓存的脚本供应商补查（并发 4）。脚本型供应商每次查询等于启一个脚本进程。
- 触发条件：频繁进出托盘/面板。
- 影响范围：挂起/网络抖动时脚本进程与 HTTP 并发；节流与并发上限已缓解。
- 严重程度：P3｜类别：性能

### [模块 13] [P3] `TrayPanel` 每次渲染都跑 `relayout`（性能）
- 文件：`src/tray-panel/TrayPanel.tsx:795-797`（`useLayoutEffect(() => { relayout(); })`，无依赖数组）
- 问题描述：每次 state 变化（hover、查询输入、tab 切换）都在 layout effect 里读 DOM、构造 `cards`、`JSON.stringify` 布局，布局变化时再发 `tray_panel_layout` IPC；虽有 lastLayout key 去重，但每次渲染仍有 DOM 读取+序列化。`onScroll={() => relayout()}` 滚轮高频触发。
- 触发条件：面板内任意交互/数据更新。
- 影响范围：面板交互帧开销。
- 严重程度：P3｜类别：性能

### [模块 13] [P3] 每次弹出托盘都失效并重取 `["settings"]`（性能）
- 文件：`src/tray-panel/TrayPanel.tsx:599` + `UsageTab.tsx:212-217`
- 问题描述：每次弹出面板：settings IPC + 用量 summary/trends 全量重取（loadUsage 两次 IPC）；弹出即重扫 DB。
- 触发条件：每次点击托盘图标。
- 影响范围：弹出首帧等待（冷开最多等 100ms）。
- 严重程度：P3｜类别：性能

### [模块 13] [P3] `DeepLinkImportHost` 绕过类型化 api 直接 invoke（功能/维护）
- 文件：`src/components/DeepLinkImportHost.tsx:21`（`invoke<unknown>("peek_pending_deeplink")`）
- 问题描述：组件重复裸调 IPC，与 api 层契约脱节；payload 类型退化为 `unknown`，后续契约变更无类型保护。
- 触发条件：深链接导入。
- 影响范围：维护性与类型安全。
- 严重程度：P3｜类别：功能

### [模块 13] [P3] 主线程上窗口事件处理中做 DB 读取（功能/性能，待核实）
- 文件：`src-tauri/src/lib.rs:415-465`（`on_window_event` CloseRequested）
- 问题描述：关闭请求分支里读 `settings`、并 `window.try_state::<store::AppState>()`；读取本身在事件回调（主线程）上执行，虽然 DB 收缩已移到 `spawn_blocking`。
- 触发条件：每次关闭/最小化到托盘。
- 影响范围：读操作通常轻量；设置读取在 Windows 主线程上（Tauri 同步命令也跑主线程），风险低。
- 严重程度：P3｜类别：功能

## 模块 14：数据库、Schema 与持久化基础

### [模块 14] [P2] 单连接全局 Mutex，无并发读（性能）
- 文件：`crates/cc-switch-core/src/database/mod.rs:129-135`
- 问题描述：全应用共用一条 `Mutex<Connection>`，任何读都与其他读/写互斥；rusqlite 读也持锁，跨 `spawn_blocking` 的读写共享这把锁。
- 触发条件：高并发读取（托盘刷新 + 前端多个 query 同时命中 DB）与写事务（rollup、导入）并发。
- 影响范围：锁竞争成为所有 DB 路径的单一瓶颈；配合长事务会放大为可感知的卡顿。
- 严重程度：P2｜类别：性能

### [模块 14] [P2] 全库内存快照 + 全局连接锁（性能）
- 文件：`crates/cc-switch-core/src/database/backup.rs:345-357`（`snapshot_to_memory`）
- 问题描述：导出/同步/备份时先持有唯一连接 Mutex，再用 SQLite Backup 把整个数据库复制进内存 Connection，之后才释放锁做 dump。库越大，持锁时间越长，期间托盘、供应商切换、CLI 等一切 DB 访问全部串行等待。
- 触发条件：手动导出、WebDAV/S3 自动同步上传、每次迁移前预备份。
- 影响范围：大库下同步或导出瞬间整个应用 DB 层冻结。
- 严重程度：P2｜类别：性能

### [模块 14] [P2] rollup_and_prune 单事务大删除持全局锁（性能）
- 文件：`crates/cc-switch-core/src/database/dao/usage_rollup.rs:196-284`
- 问题描述：定期 `rollup_and_prune` 在单个 savepoint 事务里完成「聚合全部旧日志 + 保留 dedup 收据 + DELETE 全部旧明细」，事务结束前一直持有全局连接 Mutex；`DELETE FROM proxy_request_logs WHERE created_at < ?` 在百万行库上是长事务。
- 触发条件：启动恢复后周期性维护（retain 30 天）触发。
- 影响范围：维护期间托盘与所有 DB 命令冻结，大库上可达数秒到数十秒（待核实量级）。
- 严重程度：P2｜类别：性能

### [模块 14] [P3] 热查询缺少复合索引（性能）
- 文件：`crates/cc-switch-core/src/database/schema.rs:280-298`
- 问题描述：`proxy_request_logs` 只建了单列索引 `(provider_id, app_type)`、`(created_at)`、`(model)`、`(status)`、`(session_id)`。而 usage.rs 的多数查询同时过滤 `app_type` + `created_at` 范围（+provider），SQLite 每表只能用一个索引，另一条件退回扫描。
- 触发条件：大时间范围 + provider/app 筛选的用量查询。
- 影响范围：明细日志数万行以上时查询明显变慢（待核实查询计划确认）。
- 严重程度：P3｜类别：性能

### [模块 14] [P3] 锁中毒恢复依赖持锁任务不 panic 于关键路径（功能）
- 文件：`crates/cc-switch-core/src/database/mod.rs:69-115`
- 问题描述：持锁任务 panic 后 `Mutex` 中毒，`lock_recovering` 会回滚未完成事务并清毒；但若 panic 发生在持锁的 `unchecked_transaction` 内，回滚依赖 rusqlite 的 Transaction Drop 行为，若 `is_autocommit()` 判断失败则整库永久不可用。
- 触发条件：DB 路径 panic（极少见）。
- 影响范围：数据库整体不可用（有恢复逻辑，风险低）。
- 严重程度：P3｜类别：功能

## 模块 15：客户端原生配置与文件写入基础

### [模块 15] [P2] 多文件 + DB 写不是跨资源事务（功能）
- 文件：`crates/cc-switch-core/src/live/engine.rs`（AppWriteGuard 按应用锁）、`mode/operation.rs:388-452`
- 问题描述：`AppWriteGuard` 只保证同一应用的文件写串行，不保证「文件 + DB」原子；写前 intent 记录（live-state.json）与恢复协议只能在下一次运行时补完。崩溃窗口内存在短暂不一致。
- 触发条件：切换/同步/恢复中途崩溃、断电。
- 影响范围：与模块 03 的切换非原子问题同源；属已声明的边界（见 architecture.md「仍需保留的边界」第 2 条）。
- 严重程度：P2｜类别：功能

## 模块 16：通用界面、国际化、诊断与构建测试

### [模块 16] [P3] 日志轮转上限合计约 100MiB，长期运行日志文件可能较大（性能）
- 文件：`src-tauri/src/lib.rs:513-517`
- 问题描述：`KeepSome(4)` + `max_file_size(20MiB)`，合计约 100MiB；诊断级别较高时磁盘占用上升。
- 触发条件：长期运行、Trace/Info 级别。
- 影响范围：磁盘占用可控（有上限）。
- 严重程度：P3｜类别：性能

---

## 问题优先级排序

### P1（建议尽快处理）

| # | 问题 | 模块 | 影响 |
| --- | --- | --- | --- |
| 1 | 单 SQLite 连接全局锁 + 长事务（回填 / rollup+prune / 会话导入 / 同步快照）冻结全部 DB 访问 | 14/09/11 | 大库上托盘与所有 DB 命令可感知卡死 |
| 2 | 前端轮询 + 焦点失效 + 用量级联失效的组合风暴 | 02/04/09 | 代理运行 + 用量页打开时持续 IPC 与 DB 聚合 |

> 说明：上述两项为「组合性」P1 级风险，单独来看各条目多为 P2；合并触发（代理运行 + 用量页 + 大库 + 窗口切换）时表现为明显性能退化。

### P2（一般缺陷/明显开销，建议排期）

1. `queryClient staleTime:0 + refetchOnWindowFocus` 聚焦 IPC 风暴（02）
2. `useProvidersQuery` 挂载/聚焦双重 IPC 互相取消（02）
3. 代理运行期间供应商列表 10s 轮询（02）
4. 用量脚本后台继续轮询远端接口（02）
5. 代理状态 2s 轮询常驻（04）
6. 会话阅读/列表聚焦整份重流或重扫（08）
7. `useBlockContent` 逐字符全量重扫、流式每批重建 turns（08）
8. 用量页 30s 全页重渲染 + 60s 滚动失效 + 事件级联失效（09）
9. 用量成本回填全量载入内存（09）
10. 限额查询吞错 + 日期函数非 sargable（09）
11. 去重策略全窗计数扫描（09）
12. 会话日志导入长事务（09）
13. MCP 跨应用补偿依赖各适配器（05，待核实）
14. 供应商切换多文件+DB 非原子（03/15，有恢复协议）
15. 快照全内存 + 同步锁期间上传（11）
16. Codex 历史迁移整文件读入内存（01）

### P3（轻微/改进建议，量大从略）

覆盖：启动迁移整库备份、OpenCode 表单全量序列化、非流式响应整包缓冲、30s peek 占连接、错误体多次复制、MCP/Skills/Prompt 整表失效或整目录哈希、流式 slice O(n²)、会话文件多次打开/整文件读入、请求日志 COUNT 全扫、f64 汇总精度、自定义日期范围不校验、自动同步非重试错误搁置、同步 SQL 含凭据、CLI 每命令建 runtime、托盘悬停用量并发、面板 relayout 无依赖、深链接裸 invoke、日志轮转上限等（详见各模块条目）。

## 整体风险评估

**总体：中风险。** 项目工程质量较高：代理层普遍有超时/背压/有界内存；Tauri 命令层几乎全部经 `spawn_blocking` 移出 async runtime；会话导入器用增量游标+指纹+去重；同步协议有锁/大小上限/冲突检测；前端大量使用 React Query 缓存合并与取消机制。未发现 P0。

**主要风险面：**

1. **数据库锁串行化（风险最高）**：单一 `Mutex<Connection>` 是全应用单点，任何长事务都会全局冻结。回填、rollup+prune、会话导入、同步快照四类长事务叠加时，大库用户会体验到「托盘无响应 / 设置保存卡住」。这是架构性瓶颈，建议评估读写分离（WAL + 读连接）或按写事务分批/流式化。

2. **前端轮询叠加（次高）**：代理 2s/10s 轮询 + 焦点全量重取 + 用量页 30s/60s 周期 + 事件级联失效，在「代理运行 + 用量页打开」时形成持续循环。多数路径有防抖合并，但缺总量控制（如对焦点事件与代理高流量事件的节流）。

3. **多资源非原子写入**：切换/MCP 跨应用/同步均为「文件 + DB」多步提交，依赖恢复/补偿协议兜底。这是架构文档已声明的边界，但崩溃窗口内不一致的实际暴露频度取决于写路径崩溃概率（低）。

4. **冷启动与一次性迁移**：升级后首次启动的整库备份 + 迁移 + 定价回填在启动路径上叠加，大库用户升级后首启偏慢；虽已异步化，但仍是资源峰值集中点。

**建议优先验证项（本次未实测）：**
- 大日志库（≥10 万行）上 `get_usage_summary` / `check_provider_limits` / `rollup_and_prune` 的实际耗时与锁持有时长；
- 大会话（≥50MB）在窗口聚焦重流时的实际卡顿时长；
- Skills `staleTime: Infinity` 外部变化的推送兜底是否存在；
- 同步上传时 512MB 内存上限的实际触发频率。

**审查边界**：Windows 单元测试、模拟 IPC 与纯函数测试不覆盖真实桌面交互、Unix 权限/软链接、在线授权或跨平台安装包；本报告结论基于源码静态分析，`（待核实）` 项需运行时验证。