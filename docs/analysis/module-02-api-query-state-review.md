# 模块 02 代码审查报告：前端 API、Query 与共享状态

- **审查日期**：2026-12-06
- **审查范围**：模块 02（前端 API、Query 与共享状态），遵循 [模块划分](../module-map.md) 与 [代码审查约定](../code-review.md)。
- **代码基线**：`decouple-core` @ `ad1eaa9a`（未修改任何产品或测试代码，仅输出审查文档）。
- **覆盖维度**：代码质量、逻辑正确性、前后端序列化与 IPC 契约、边界条件、错误处理与部分写入恢复、并发与缓存一致性、性能与可维护性、既有测试漏检原因。

---

## 一、本轮审查范围与实际核查清单

### 1.1 源码覆盖清单

| 层次 | 已核查文件 | 核查重点 |
| --- | --- | --- |
| 前端 IPC 门面层 | `src/lib/api/index.ts`、`types.ts`、`providers.ts`、`proxy.ts`、`failover.ts`、`globalProxy.ts`、`settings.ts`、`usage.ts`、`subscription.ts`、`auth.ts`、`dsh.ts`、`mcp.ts`、`skills.ts`、`prompts.ts`、`profiles.ts`、`sessions.ts`、`deeplink.ts`、`env.ts`、`omo.ts`、`model-fetch.ts`、`connectivity-check.ts`、`customIcons.ts`、`trayNavigation.ts`、`vscode.ts`、`desktopApp.ts`、`desktopEvents.ts`、`desktopPaths.ts`、`desktopWindow.ts`、`startup.ts`、`startupDialog.ts`；`src/tray-panel/api.ts` | 全部 301 个前端 `invoke` 命令名与参数结构、`Channel` 流式传输、事件订阅与异常清理、URL 与配置补丁预检、分层边界 |
| React Query 客户端与缓存层 | `src/lib/query/index.ts`、`queryClient.ts`、`queries.ts`、`mutations.ts`、`invalidation.ts`、`lastGoodReset.ts`、`polling.ts`、`providerActions.ts`、`providerCache.ts`、`authCache.ts`、`dshAccount.ts`、`failover.ts`、`omo.ts`、`profiles.ts`、`prompts.ts`、`proxy.ts`、`proxyKeys.ts`、`customIcons.ts`、`sessionCache.ts`、`sessions.ts`、`skillDiscoveryState.ts`、`subscription.ts`、`subscriptionKeys.ts`、`usage.ts`、`usageKeys.ts` | `QueryClient` 全局策略、写前冷读取消（`invalidateQueriesAfterChange`）、恢复重置（`resetQueriesAfterRestore`）、`keep-last-good` 瞬时容错窗口、按应用/身份失效隔离、轮询上下界 |
| 共享状态、事件桥与基础工具 | `src/hooks/useTauriEvent.ts`、`useProfileCacheBridge.ts`、`useUsageCacheBridge.ts`、`useUsageEventBridge.ts`、`useUsageAutoRefresh.ts`、`useLastValidValue.ts`、`useLatestRef.ts`、`useDelayedFlag.ts`、`useGlobalProxy.ts`、`useProxyStatus.ts`、`useSidebarStatus.ts`、`useSettings.ts`；`src/lib/localCache.ts`、`cacheValidation.ts`、`windowActivity.ts`、`tauriEventCleanup.ts`、`modelsDev.ts`、`modelsDevAutoSync.ts`、`clipboard.ts`、`frontendLogger.ts`、`unsavedChanges.ts` | Tauri 事件竞态与延迟退订、托盘与主窗口缓存同步桥、窗口最小化/隐藏焦点管理、`localStorage` Schema 校验、共享表单脏状态与脱敏日志 |
| 全局类型与应用能力表 | `src/types.ts`、`src/types/env.ts`、`icon.ts`、`omo.ts`、`proxy.ts`、`subscription.ts`、`usage.ts`；`src/config/appCapabilities.ts`、`src/config/appConfig.tsx` | 5 类应用能力矩阵（`MODE_APP_IDS` / `STACK_APP_IDS` / `nativeCatalog` 等）、跨层 `camelCase` / `snake_case` 与 `null` / `undefined` 对齐 |
| 后端命令与事件发射交叉核对 | `src-tauri/src/lib.rs`、`tray_panel.rs`、`tray.rs`、`tray/usage_refresh.rs`、`services/usage_refresh.rs`、`services/agy_quota.rs`、`services/profile_events.rs`、`commands/misc.rs`、`commands/settings.rs`、`commands/proxy.rs`、`commands/failover.rs`、`commands/usage.rs`、`commands/subscription.rs`、`commands/auth.rs`、`commands/claude_account.rs`、`commands/agy_account.rs`、`commands/dsh.rs`、`commands/session_manager.rs`、`commands/plugin.rs`、`commands/import_export.rs`；`crates/cc-switch-core/src/services/skill.rs` | 命令注册表与 `#[cfg(feature = "session-monitor")]` 门控、Serde 属性、`usage-cache-updated` / `provider-switched` / `profile-applied` 事件载荷 |
| 关联测试与 Mock 夹具 | `tests/msw/tauriMocks.ts`、`src/lib/api/model-fetch.test.ts`、`tests/lib/*.test.{ts,tsx}`、`tests/hooks/useTauriEvent.test.tsx`、`useProfileCacheBridge.test.tsx`、`useUsageCacheBridge.test.tsx`、`useUsageEventBridge.test.tsx`、`useUsageAutoRefresh.test.tsx`、`useAuthQuotaCache.test.tsx`、`useScriptUsageIdentity.test.tsx`、`useSettings.test.tsx`、`useProxyStatus.test.tsx` | 核查缓存一致性断言覆盖面及既有测试漏检根因 |

### 1.2 严重度分级标准

| 级别 | 定义 |
| --- | --- |
| **P0** | 数据丢失、崩溃闪退、安全漏洞 |
| **P1** | 核心功能或持久化缓存链路确定性失效、系统级配置与 UI 状态永久分裂 |
| **P2** | 跨窗口/跨层契约不一致、部分写入后缓存失真、合法输入被前端误拦截、后台资源/配额异常消耗 |
| **P3** | 缓存 GC/失效粒度欠佳、并发渲染纯度隐患、编译特性裁剪降级缺失与测试夹具偏差 |

---

## 二、已确认问题汇总表

| 编号 | 严重度 | 维度 | 简要描述 | 主要位置 |
| --- | --- | --- | --- | --- |
| M02-01 | **P1** | 序列化契约 / 边界条件 | `isSkillDiscoveryCache` 未兼容 Rust `Option::None` 序列化的 `null`，含无 README 技能时整份本地发现缓存校验失败被丢弃 | `src/lib/cacheValidation.ts:4-5, 25`、`crates/cc-switch-core/src/services/skill.rs:69-71` |
| M02-02 | **P1** | 并发竞态 / 状态一致性 | `useSettings` 在 `saveMutation` 后用闭包旧 `data` 判断差异，快速连切时漏调 `setAutoLaunch` 与 `skipClaudeOnboarding` 系统同步 | `src/hooks/useSettings.ts:190-245, 310-366`、`src/lib/query/mutations.ts:290-304` |
| M02-03 | **P2** | 跨窗口同步 / 事件契约 | 托盘刷新 `codex_oauth` 与 `claude_official` 托管账号额度时未发射 `usage-cache-updated`，且 `useUsageCacheBridge` 无对应处理分支 | `src-tauri/src/services/usage_refresh.rs:318-343, 389-408`、`src/hooks/useUsageCacheBridge.ts:56-103` |
| M02-04 | **P2** | 前后端契约 / 错误处理 | `settingsApi.openExternal` 前端 URL 预检拦截后端合法支持的 `mailto:` 与裸域名，且 `try/catch` 自吞协议错误 | `src/lib/api/settings.ts:237-248`、`src-tauri/src/commands/misc.rs:50-79` |
| M02-05 | **P2** | 错误恢复 / 缓存失效 | `useUpdateAppProxyConfig` 失败不回读收敛；`useUpdateGlobalProxyConfig` 与 `useSetProxyClientHost` 重写客户端后未失效 `["providers"]` | `src/lib/query/proxy.ts:75-100, 262-369`、`src-tauri/src/commands/proxy.rs:261-298` |
| M02-06 | **P2** | 性能 / 缓存一致性 | `useProvidersQuery("dsh")` 挂载自取消双查、普通切窗与 10 秒轮询无差别级联重拉，而 `invalidateProviderCaches("dsh")` 遗漏 `DSH_ACCOUNT_STATUS_KEY` | `src/lib/query/queries.ts:63-92`、`src/lib/query/providerCache.ts:48-93`、`src/lib/query/dshAccount.ts:6-27` |
| M02-07 | **P2** | 后台轮询 / 外部配额 | 远端脚本用量与官方订阅额度轮询硬编码 `refetchIntervalInBackground: true`，窗口最小化或常驻托盘时持续请求第三方接口 | `src/lib/query/queries.ts:257`、`src/lib/query/subscription.ts:96` |
| M02-08 | **P3** | 缓存生命周期 / 错误恢复 | `modelsDevQueryOptions` 注释声称 `gcTime` 对齐 1 小时 `staleTime` 但实写 5 分钟；`syncModelsDevPricingOnStartup` 永久缓存首次失败 Promise | `src/lib/modelsDev.ts:51-61`、`src/lib/modelsDevAutoSync.ts:20-24` |
| M02-09 | **P3** | 失效粒度 / 性能 | `usageLogQueryFilters` 过宽，每次新日志事件或每分钟滚动窗口刷新都会取消并重查单条历史请求详情与单会话汇总 | `src/lib/query/usageKeys.ts:152-157`、`src/hooks/useUsageEventBridge.ts:34-37`、`src/hooks/useUsageAutoRefresh.ts:79-87` |
| M02-10 | **P3** | 代码质量 / 特性边界 | `useUsageQuery`、`useQuotaKeepLastGood`、`useLastValidValue` 在渲染期可变改写 `ref.current`；`session-monitor` 裁剪特性缺少前端能力门控 | `src/lib/query/queries.ts:273-280`、`src/lib/query/subscription.ts:61-69`、`src/hooks/useLastValidValue.ts:12-14`、`src-tauri/src/lib.rs:629, 866-897` |

---

## 三、问题详情与调用链分析

### [M02-01] [P1] `isSkillDiscoveryCache` 未兼容 Rust `Option::None` 序列化的 `null`，含无 README 技能时整份本地发现缓存校验失败被丢弃

- **问题位置**：
  - 本地缓存校验器：[src/lib/cacheValidation.ts:4-5, 13-27](../../src/lib/cacheValidation.ts#L4-L27)
  - 前端接口类型定义：[src/lib/api/skills.ts:36-46](../../src/lib/api/skills.ts#L36-L46)
  - 缓存读写接入点：[src/lib/query/queries.ts:154-199](../../src/lib/query/queries.ts#L154-L199)
  - 后端序列化定义：[crates/cc-switch-core/src/services/skill.rs:58-72](../../crates/cc-switch-core/src/services/skill.rs#L58-L72)
- **触发条件**：仓库技能发现结果（`discover_available_skills`）中存在任意一个 `readme_url` 为 `None` 的条目，写入 `localStorage` 后重新加载窗口（如重启应用、轻量模式销毁重建主窗口）。
- **具体表现与判断依据**：
  1. 后端 `crates/cc-switch-core/src/services/skill.rs:69-71` 定义：
     ```rust
     #[serde(rename = "readmeUrl")]
     pub readme_url: Option<String>,
     ```
     该字段未加 `#[serde(skip_serializing_if = "Option::is_none")]`，因此当技能无 README 链接时，Tauri IPC 返回给前端的对象固定包含 `"readmeUrl": null`。
  2. `useDiscoverableSkillsQuery`（`queries.ts:169`）调用 `writeLocalCache(DISCOVERABLE_SKILLS_CACHE_KEY, result)` 将包含 `"readmeUrl": null` 的数组原样序列化存入 `localStorage`。
  3. 下次初始化 Query 读取 `initialData` 时，`readLocalCache(DISCOVERABLE_SKILLS_CACHE_KEY, isSkillDiscoveryCache)` 调用 `isDiscoverableSkill`（`cacheValidation.ts:25`）检查 `optionalString(value.readmeUrl)`；而 `optionalString`（第 4–5 行）定义为：
     ```ts
     const optionalString = (value: unknown): value is string | undefined =>
       value === undefined || typeof value === "string";
     ```
     传入 `null` 时返回 `false`，导致 `value.skills.every(isDiscoverableSkill)` 立即判定整份缓存非法并返回 `undefined`。
  4. 前端 TS 接口 `DiscoverableSkill`（`src/lib/api/skills.ts:44`）仅声明了 `readmeUrl?: string` 而非 `string | null`，在编译期掩盖了 `null` 值的存在。
- **潜在影响**：Skills 发现页依赖 `DISCOVERABLE_SKILLS_CACHE_KEY`（配合 `staleTime: Infinity`）避免每次启动重新抓取全部 GitHub 技能仓库；只要上百个发现技能中有任意一个 `readmeUrl` 为 `null`，本地持久化缓存便 **100% 读取失败**，每次重开窗口都会丢失缓存并退化为空状态或被迫重新联网拉取。
- **既有测试漏检原因**：[tests/lib/localCache.test.ts:22-37](../../tests/lib/localCache.test.ts#L22-L37) 手工构造的 `skill` 测试夹具直接省略了 `readmeUrl` 字段（JS 中为 `undefined`），未按后端 `serde_json` 真实输出构造 `readmeUrl: null`。

---

### [M02-02] [P1] `useSettings` 在 `saveMutation` 后用闭包旧 `data` 判断差异，快速连切时漏调 `setAutoLaunch` 与 `skipClaudeOnboarding` 系统同步

- **问题位置**：
  - [src/hooks/useSettings.ts:190-245](../../src/hooks/useSettings.ts#L190-L245)（`autoSaveSettings`）
  - [src/hooks/useSettings.ts:310-366](../../src/hooks/useSettings.ts#L310-L366)（`saveSettings`）
  - [src/lib/query/mutations.ts:290-304](../../src/lib/query/mutations.ts#L290-L304)（`useSaveSettingsMutation`）
- **触发条件**：用户在设置页连续切换「开机自启」（`launchOnStartup`）或「跳过 Claude Code 初次安装确认」（`skipClaudeOnboarding`）（例如关 → 开 → 关），第二次调用发生在 React 因新 `useSettingsQuery` 数据重渲染并替换 `autoSaveSettings` 闭包之前。
- **具体表现与判断依据**：
  1. `useSettings.ts:190-194` 针对 `enableClaudePluginIntegration` 专门写了防竞态保护与注释：
     ```ts
     // 在 mutate 之前从实时缓存捕获上一次持久化的插件集成状态，
     // 避免 closure 里的 data 因 React 尚未 re-render 而滞后
     const prevPluginEnabled = queryClient.getQueryData<Settings>(["settings"])?.enableClaudePluginIntegration;
     await saveMutation.mutateAsync(payload);
     ```
  2. 但紧随其后的开机自启同步（第 199–201 行）与 Claude 引导跳过同步（第 216–219 行，以及 `saveSettings` 第 322–325、338–340 行）却仍直接读取闭包中的旧 `data`：
     ```ts
     if (payload.launchOnStartup !== undefined && payload.launchOnStartup !== data?.launchOnStartup) {
       await settingsApi.setAutoLaunch(payload.launchOnStartup);
     }
     ```
  3. 当初始 `data.launchOnStartup` 为 `false` 时：第一次切为 `true` 会写入 `settings.json` 并开启系统自启；若用户在 `autoSaveSettings` 后续异步步骤（如 `updateTrayMenu`）完成及组件重渲染前立刻切回 `false`，第二次调用进入同一旧闭包，`saveMutation.mutateAsync({ launchOnStartup: false })` 会将 `settings.json` 写回 `false`，但 `payload.launchOnStartup (false) !== data?.launchOnStartup (false)` 为 `false`，**导致 `settingsApi.setAutoLaunch(false)` 被静默跳过**（`skipClaudeOnboarding` 同理漏调 `clearClaudeOnboardingSkip` / `applyClaudeOnboardingSkip`）。
- **潜在影响**：UI 与 `settings.json` 显示「开机自启已关闭」（或「跳过初次安装确认已关闭」），但操作系统自启项（注册表 / LaunchAgent）或 `~/.claude.json` 中的 `hasCompletedOnboarding` 仍保持开启，形成持久化设置与系统实际状态的不一致。
- **既有测试漏检原因**：[tests/hooks/useSettings.test.tsx:125-160](../../tests/hooks/useSettings.test.tsx#L125-L160) 仅验证单次保存动作且将 `useSettingsQuery` Mock 为固定对象，未覆盖同一渲染周期或未完成异步尾巴期间的连续两次翻转。

---

### [M02-03] [P2] 托盘刷新 `codex_oauth` 与 `claude_official` 托管账号额度时未发射 `usage-cache-updated`，且 `useUsageCacheBridge` 无对应处理分支

- **问题位置**：
  - 托盘并行额度刷新：[src-tauri/src/tray/usage_refresh.rs:81-130](../../src-tauri/src/tray/usage_refresh.rs#L81-L130)
  - 后端共享额度查询写入：[src-tauri/src/services/usage_refresh.rs:72-78, 318-343, 389-408, 439-444](../../src-tauri/src/services/usage_refresh.rs#L318-L408)
  - 前端缓存同步桥：[src/hooks/useUsageCacheBridge.ts:56-103](../../src/hooks/useUsageCacheBridge.ts#L56-L103)
- **触发条件**：当前激活的 Codex 供应商使用托管 `codex_oauth` 账号（`TrayUsageSource::ManagedCodex(account_id)`），或当前激活的 Claude 供应商绑定了托管 `claude_official` 账号（`TrayUsageSource::ClaudeAccount(account_id)`）；主窗口打开期间，用户悬停托盘图标或弹出托盘快捷面板触发后台刷新。
- **具体表现与判断依据**：
  1. 在 `src-tauri/src/services/usage_refresh.rs` 中，`provider_usage`（第 72–78 行）和 `subscription_quota`（第 439–444 行）写入 `UsageCache` 后均会发射 `"usage-cache-updated"` 事件（携带 `revision`），主窗口 `useUsageCacheBridge` 收到后读取修订快照并更新 `usageKeys.script(...)` 或 `subscriptionKeys.quota(...)`。
  2. 但同一文件内的 `codex_quota`（第 338–341 行）与 `claude_quota`（第 401–406 行）在查询完成后仅调用 `app_state.usage_cache.put_codex_oauth(...)` / `put_claude_account(...)` 与 `on_cached(app)` 刷新托盘，**未发射任何前端通知事件，也未提供修订号快照读取接口**。
  3. 前端 `useUsageCacheBridge.ts:62-84` 同样只处理 `payload.kind === "script"` 与 `payload.kind === "subscription"`，无法同步更新主窗口正在展示的 `["codex_oauth", "quota", accountId]` 或 `["claude_official", "quota", accountId]` 缓存。
- **潜在影响**：当托盘刷新出新的剩余额度百分比、重置时间或凭据过期状态（`CredentialStatus::Expired`）时，托盘快捷面板与旁边打开的主窗口供应商卡片同屏显示不一致的数据，直到主窗口下一轮定时轮询或手动点击刷新。
- **既有测试漏检原因**：[tests/hooks/useUsageCacheBridge.test.tsx:32](../../tests/hooks/useUsageCacheBridge.test.tsx#L32) 仅对 `["script", "subscription"]` 做了参数化测试，未覆盖托管 OAuth / 绑号官方卡两类额度源。

---

### [M02-04] [P2] `settingsApi.openExternal` 前端 URL 预检拦截后端合法支持的 `mailto:` 与裸域名，且 `try/catch` 自吞协议错误

- **问题位置**：
  - [src/lib/api/settings.ts:237-248](../../src/lib/api/settings.ts#L237-L248)（`settingsApi.openExternal`）
  - [src-tauri/src/commands/misc.rs:50-79](../../src-tauri/src/commands/misc.rs#L50-L79)（`validate_external_url` / `open_external`）
- **触发条件**：前端调用 `settingsApi.openExternal(url)` 打开 `mailto:...` 链接，或打开未带 `https://` 前缀的裸域名链接（如用户手填的 `websiteUrl` / `homepage`：`example.com/docs`）。
- **具体表现与判断依据**：
  1. 后端 `misc.rs:50-68` 的 `validate_external_url` 明确支持 `http:`、`https:`、`mailto:` 三种协议，并对 `url::ParseError::RelativeUrlWithoutBase`（裸域名）自动补齐 `https://` 前缀。
  2. 前端 `settingsApi.openExternal` 却写为：
     ```ts
     async openExternal(url: string): Promise<void> {
       try {
         const parsed = new URL(url);
         if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
           throw new Error("Unsupported URL scheme");
         }
       } catch {
         throw new Error("Invalid URL");
       }
       await invoke("open_external", { url });
     }
     ```
     裸域名在 `new URL(url)` 处直接抛错，`mailto:` 在协议判断处抛错，二者均在到达 IPC 前被前端拒绝；同时内部抛出的 `new Error("Unsupported URL scheme")` 被外层无差别的 `catch` 当场吞掉并覆盖为 `"Invalid URL"`。
- **潜在影响**：后端专门实现的裸域名自动补全与 `mailto:` 支持经由 `settingsApi.openExternal` 调用时完全失效，且错误提示丢失了真实的协议受限原因。
- **既有测试漏检原因**：[tests/lib/settingsApi.test.ts](../../tests/lib/settingsApi.test.ts) 未包含任何 `openExternal` 测试用例。

---

### [M02-05] [P2] `useUpdateAppProxyConfig` 失败不回读收敛；`useUpdateGlobalProxyConfig` 与 `useSetProxyClientHost` 重写客户端后未失效 `["providers"]`

- **问题位置**：
  - [src/lib/query/proxy.ts:75-100, 262-369](../../src/lib/query/proxy.ts#L262-L369)（`useUpdateProxyConfig`、`useUpdateGlobalProxyConfig`、`useSetProxyClientHost`、`useUpdateAppProxyConfig`）
  - [src-tauri/src/commands/proxy.rs:235-244, 261-298, 319-324](../../src-tauri/src/commands/proxy.rs#L261-L298)
- **触发条件**：
  1. `useUpdateAppProxyConfig` 调用 `update_proxy_config_for_app` 在更新数据库或内存参数中途失败；
  2. 路由/聚合模式运行中，通过 `useUpdateGlobalProxyConfig` 修改监听地址/端口（触发代理重启与 `resync_routes`），或通过 `useSetProxyClientHost` 修改代理客户端地址（触发 `save_proxy_client_host` 重写已挂载客户端文件）；
  3. 调用兼容封装 `useUpdateProxyConfig`。
- **具体表现与判断依据**：
  1. **失败回读不一致**：同文件内的 `useSetProxyTakeoverForApp`、`useUpdateGlobalProxyConfig`、`useSetProxyClientHost` 均在 `onSettled` 中执行 `invalidateQueriesAfterChange` 以收敛非原子写入失败后的半成品状态，唯独 `useUpdateAppProxyConfig`（`proxy.ts:345`）只在 `onSuccess` 中失效缓存，失败时保留可能已失真的旧缓存。
  2. **遗漏客户端模式与聚合状态缓存**：后端 `update_global_proxy_config`（`restarted == true` 时调用 `crate::mode::controller::resync_routes`）与 `set_proxy_client_host`（调用 `save_proxy_client_host`）都会重写所有处于路由/聚合模式应用的客户端 live 配置。当客户端重写部分失败或改变了 Codex 目录/客户端状态时，前端仅失效了 `globalProxyConfig` / `proxyStatus` 或 `proxyClientHost`，**未失效 `["providers"]`（包含 `["providers", app, "mode"]` 与 `["providers", app, "stack"]`）**。
  3. **遗留 Hook 未对齐取消语义**：`useUpdateProxyConfig`（`proxy.ts:81`）仍直接调用 `queryClient.invalidateQueries({ queryKey: ["proxyConfig"] })`，既未使用 `invalidateQueriesAfterChange` 取消写前在途冷读，也未同步失效 `proxyKeys.globalConfig` 与 `["providers"]`。
- **潜在影响**：修改全局监听端口或客户端主机地址后（尤其在某客户端文件只读报错时），应用页的 `attached` 模式状态或 Codex 聚合页的 `staleClients` 提示无法及时反映真实磁盘状态。
- **既有测试漏检原因**：[tests/lib/queryWriteConsistency.test.tsx:398-401](../../tests/lib/queryWriteConsistency.test.tsx#L398-L401) 仅筛选 `["takeover", "global proxy save"]` 测试失败收敛，跳过了 `"app proxy save"`；且第 230–250 行的期望键列表仅核对了代理配置自身键，未覆盖后端联动重写的 `["providers", app, "mode" | "stack"]`。

---

### [M02-06] [P2] `useProvidersQuery("dsh")` 挂载自取消双查、普通切窗与 10 秒轮询无差别级联重拉，而 `invalidateProviderCaches("dsh")` 遗漏 `DSH_ACCOUNT_STATUS_KEY`

- **问题位置**：
  - [src/lib/query/queries.ts:63-92](../../src/lib/query/queries.ts#L63-L92)（`useProvidersQuery`）
  - [src/lib/query/providerActions.ts:68-74](../../src/lib/query/providerActions.ts#L68-L74)（`refreshNativeProviderCatalog`）
  - [src/lib/query/providerCache.ts:48-93](../../src/lib/query/providerCache.ts#L48-L93)（`invalidateProviderCaches`）
  - [src/lib/query/dshAccount.ts:6-27](../../src/lib/query/dshAccount.ts#L6-L27)（`DSH_ACCOUNT_STATUS_KEY`、`resetDshAccountStatus`）
  - [src/config/appCapabilities.ts:45-53](../../src/config/appCapabilities.ts#L45-L53)（仅 `dsh` 具有 `nativeCatalog: true`）
- **触发条件**：打开 DSH 页面、在可见状态下 `Alt+Tab` 切换窗口焦点、本地代理开启期间停留在 DSH 页面（每 10 秒轮询），或在外部 DSH Web/Desktop 切换登录账号后回到 CC Switch。
- **具体表现与判断依据**：
  1. **挂载期自取消与双倍读取**：`useProvidersQuery("dsh")` 渲染时，`useQuery(providersQueryOptions("dsh"))` 立即发起 `getAll("dsh")` + `getCurrent("dsh")`；同一挂载周期的 `useEffect`（第 77 行）又立即调用 `refreshNativeProviderCatalog(queryClient, "dsh")`，在 `providersApi.refresh("dsh", false)` 返回后无条件调用 `invalidateProviderCaches(client, "dsh", "live")`（内部执行 `cancelQueries` + `invalidateQueries`），取消或推翻刚刚完成的首次读取并重拉一遍。
  2. **三重监听与 10 秒轮询无差别级联失效**：`queries.ts:80-82` 同时绑定了 `window.addEventListener("focus", refresh)`、`document.addEventListener("visibilitychange", onVisibility)` 与 `focusManager.subscribe(...)`，并在 `isProxyRunning` 为真时每 10 秒调用 `refresh()`。不同于全局 `FocusManager`（窗口原本可见时 `Alt+Tab` 不会重复触发），原生 `window` `focus` 每次切回都会触发；且即使后端 `refresh_provider_catalog` 确认磁盘原生文件未发生任何变化，前端仍无条件取消并重查 `["providers", "dsh"]`（含 `mode`、`stack`）、`availableProvidersForFailover`、`failoverQueue`、`providerHealthBadges`。
  3. **遗漏 `DSH_ACCOUNT_STATUS_KEY`**：`providerCache.ts:66-92` 在 `claude` 刷新时清理 `claudeLoginQueryKeys`、在 `agy` 刷新时调用 `resetAgyAccountQuota(client)` 并失效 `["managed-auth-status", "agy_oauth"]`，但对 `dsh` 的 `switch` / `mode` / `live` 分支**完全没有触碰 `DSH_ACCOUNT_STATUS_KEY`（`["dsh-account-status"]`）**（`invalidateProfileCaches` 同样未覆盖）。当用户在外部 DSH Desktop/Web 切换或退出账号后回到窗口，目录虽重读了，但顶部共享账号状态卡片因 `staleTime: 30_000` 仍继续显示旧账号和旧余额。
- **潜在影响**：DSH 视图在无外部变更时承受多余的挂载双查、切窗全量重查与 10 秒级联失效抖动；而在外部 DSH 登录身份真正变更时反而残留旧账号状态。
- **既有测试漏检原因**：[tests/lib/providerRefresh.test.tsx:105-109](../../tests/lib/providerRefresh.test.tsx#L105-L109) 在挂载后立即执行了 `api.getAll.mockClear()`，人为抹去了挂载期的双查调用计数；第 218–226 行仅模拟了 `focusManager.setFocused(false -> true)`，未触发原生 `window` `focus` 事件；[tests/lib/providerCache.test.ts:146-173](../../tests/lib/providerCache.test.ts#L146-L173) 仅校验了 `claude` 与 `agy` 的账号状态联动，未校验 `dsh`。

---

### [M02-07] [P2] 远端脚本用量与官方订阅额度轮询硬编码 `refetchIntervalInBackground: true`，窗口最小化或常驻托盘时持续请求第三方接口

- **问题位置**：
  - [src/lib/query/queries.ts:246-259](../../src/lib/query/queries.ts#L246-L259)（`useUsageQuery`：`refetchIntervalInBackground: true`）
  - [src/lib/query/subscription.ts:91-98](../../src/lib/query/subscription.ts#L91-L98)（`autoRefetch`：`refetchIntervalInBackground: Boolean(refetchInterval)`，作用于 `useSubscriptionQuota`、`useCodexOauthQuota`、`useClaudeAccountQuota`）
- **触发条件**：开启默认设置 `minimizeToTrayOnClose: true` 后用户点击关闭将主窗口隐藏至托盘（或最小化窗口），且当前页面挂载的供应商开启了自动查询间隔（默认 5 分钟）。
- **具体表现与判断依据**：
  1. 仓库通过 [src/lib/windowActivity.ts](../../src/lib/windowActivity.ts) 专门将窗口隐藏与最小化映射为 `focusManager.setFocused(false)`，使得本地用量统计（`src/lib/query/usage.ts` 全部显式设为 `refetchIntervalInBackground: false`）、代理状态轮询（`useProxyStatusQuery`）和会话自动扫描（`useUsageAutoRefresh`）在窗口隐藏期间全部停止后台轮询。
  2. 然而需要发起真实公网 HTTP 请求、OAuth 令牌刷新乃至拉起 CLI 子进程的 `useUsageQuery` 与 `subscription.ts` 全部四类额度查询，却显式开启了 `refetchIntervalInBackground: true`。
  3. 同时托盘菜单与托盘快捷面板在用户悬停或点开时已有独立的按需刷新链路（`refresh_all_usage_in_tray` / `refresh_panel_provider_usage`），无需隐藏的主窗口在后台空转轮询。
- **潜在影响**：应用隐藏常驻托盘期间持续向第三方供应商余额接口、Anthropic/OpenAI 官方订阅额度接口发起周期性后台请求，浪费 API 限流配额（增加触发 HTTP 429 概率）、唤醒网络与后台进程。
- **既有测试漏检原因**：[tests/lib/usagePolling.test.tsx:35-64](../../tests/lib/usagePolling.test.tsx#L35-L64) 仅校验了超大分钟数（`2 ** 64`）被钳制在安全定时器范围内，未验证 `focusManager.setFocused(false)` 时后台轮询是否暂停。

---

### [M02-08] [P3] `modelsDevQueryOptions` 注释声称 `gcTime` 对齐 1 小时 `staleTime` 但实写 5 分钟；`syncModelsDevPricingOnStartup` 永久缓存首次失败 Promise

- **问题位置**：
  - [src/lib/modelsDev.ts:5, 51-61](../../src/lib/modelsDev.ts#L51-L61)（`modelsDevQueryOptions`）
  - [src/lib/modelsDevAutoSync.ts:20-24](../../src/lib/modelsDevAutoSync.ts#L20-L24)（`syncModelsDevPricingOnStartup`）
- **触发条件**：
  1. 打开供应商编辑页触发 `prefetchQuery(modelsDevQueryOptions)`，关闭编辑页超过 5 分钟（但不足 1 小时）后再次打开；
  2. 应用启动时网络/代理瞬时未就绪导致 `syncModelsDevPricingOnStartup()` 首次调用 reject。
- **具体表现与判断依据**：
  1. `modelsDev.ts:52-55` 的设计注释明确写明：“表单只预取不订阅，没有订阅者时缓存按 `gcTime` 回收（默认 5 分钟），这里与 `staleTime` 对齐。”但第 59–60 行代码实际写成了：
     ```ts
     staleTime: MODELS_DEV_STALE_TIME_MS, // 60 * 60 * 1000
     gcTime: 5 * 60 * 1000,
     ```
     由于预取没有活跃订阅者，5 分钟后 `["models-dev"]` 缓存即被 React Query 垃圾回收，导致随后 55 分钟内再次打开表单仍会重新下载整份 `models.dev` 目录。
  2. `modelsDevAutoSync.ts:20-24` 定义模块级变量 `let startupSync: Promise<ModelsDevSyncResult> | null = null;`，`syncModelsDevPricingOnStartup` 直接 `startupSync ??= syncModelsDevPricing()`，未在 Promise reject 时将 `startupSync` 置回 `null`，导致首次瞬时失败被永久缓存。
- **潜在影响**：用户相隔数分钟多次编辑供应商时重复通过后端下载大型公共模型目录；启动期瞬时网络抖动后该窗口期内无法重入启动同步。
- **既有测试漏检原因**：[tests/lib/modelsDevAutoSync.test.ts:35-56](../../tests/lib/modelsDevAutoSync.test.ts#L35-L56) 仅测试了 `syncModelsDevPricingOnStartup` 成功去重与 `syncModelsDevPricing` 失败透传，未覆盖 `syncModelsDevPricingOnStartup` 失败重试及 `modelsDevQueryOptions.gcTime` 配置。

---

### [M02-09] [P3] `usageLogQueryFilters` 过宽，每次新日志事件或每分钟滚动窗口刷新都会取消并重查单条历史请求详情与单会话汇总

- **问题位置**：
  - [src/lib/query/usageKeys.ts:130-139, 152-157](../../src/lib/query/usageKeys.ts#L152-L157)
  - [src/hooks/useUsageEventBridge.ts:34-37](../../src/hooks/useUsageEventBridge.ts#L34-L37)
  - [src/hooks/useUsageAutoRefresh.ts:79-87](../../src/hooks/useUsageAutoRefresh.ts#L79-L87)
- **触发条件**：用户打开某条已完成请求的详情抽屉（`useRequestDetail(requestId)`，键为 `["usage", "detail", requestId]`）或查看历史会话汇总（`useSessionUsageSummary`，键为 `["usage", "session", appType, sessionId]`），同时后台代理持续写入新请求日志（200ms 合并发射 `usage-log-recorded`）或用量页开启滚动时间范围（每 60s 触发 `invalidateQueries(usageLogQueryFilters)`）。
- **具体表现与判断依据**：`usageLogQueryFilters` 的谓词仅排除了 `queryKey[1] === "script"` 与 `queryKey[1] === "pricing"`。单条已完成请求的 `RequestLogDetail` 不会随后续新请求写入或跨午夜滚动范围变化而改变（唯一会回填历史成本的模型定价修改走的是完整的 `localUsageQueryFilters`），但当前每次 `usage-log-recorded` 都会调用 `invalidateQueriesAfterChange` 取消并重发 `get_request_detail` IPC。
- **潜在影响**：代理高频请求期间查看单条日志详情会产生冗余的在途取消与 SQLite 查询（注：仅当 `rebuild_codex_usage` 重建历史日志时才可能影响旧 ID，常规新日志记录无需重查 `detail`）。
- **既有测试漏检原因**：[tests/hooks/useUsageEventBridge.test.tsx:91, 101, 114](../../tests/hooks/useUsageEventBridge.test.tsx#L91-L114) 为测试 `usageKeys.script("detail", "claude")` 不会与第二段为 `"detail"` 的键混淆，直接用 `usageKeys.detail("claude")` 充当“应当重取的本地统计键”并断言 `toHaveBeenCalledTimes(2)`，使过宽匹配被测试锁定。

---

### [M02-10] [P3] `useUsageQuery`、`useQuotaKeepLastGood`、`useLastValidValue` 在渲染期可变改写 `ref.current`；`session-monitor` 裁剪特性缺少前端能力门控

- **问题位置**：
  - 渲染期写 Ref：[src/lib/query/queries.ts:273-280](../../src/lib/query/queries.ts#L273-L280)、[src/lib/query/subscription.ts:61-69](../../src/lib/query/subscription.ts#L61-L69)、[src/hooks/useLastValidValue.ts:12-14](../../src/hooks/useLastValidValue.ts#L12-L14)
  - 编译特性门控：[src-tauri/Cargo.toml:20-26](../../src-tauri/Cargo.toml#L20-L26)、[src-tauri/src/lib.rs:629, 866-897](../../src-tauri/src/lib.rs#L866-L897)、[src/lib/api/sessions.ts:28-115](../../src/lib/api/sessions.ts#L28-L115)、[src/lib/api/usage.ts:238-252](../../src/lib/api/usage.ts#L238-L252)、[src/lib/api/settings.ts:273-275](../../src/lib/api/settings.ts#L273-L275)
- **具体表现与判断依据**：
  1. 上述三个 Hook 均在组件 render 函数执行期间直接赋值 `lastGoodRef.current.snap = lastGood` 或 `ref.current = value`。在 React 18 并发渲染或 `StrictMode` 双调用下，未提交即被丢弃的渲染分支若已改写 `ref.current`（如确定性错误分支清空 `snap = null`），会影响后续重试渲染读取到的前序快照。
  2. 后端 `src-tauri` 将 `session-monitor` 设计为可裁剪的 Cargo feature，并对 `list_sessions`、`sync_session_usage`、`rebuild_codex_usage`、`get_session_usage_last_sync`、`get_usage_data_sources`、`get_codex_sessions_disk_usage` 等 16 个命令加了 `#[cfg(feature = "session-monitor")]`；但前端既无对应的运行时能力查询，也无未注册命令的降级兜底，若以 `--no-default-features` 构建桌面端将直接在多处页面抛出 `Command ... not found` 错误。
- **潜在影响**：React 并发渲染下 `keep-last-good` 边缘状态纯度不足；裁剪 `session-monitor` 构建桌面包时前端无法优雅隐藏或降级会话相关入口。
- **既有测试漏检原因**：[tests/lib/keepLastGoodUsage.test.ts](../../tests/lib/keepLastGoodUsage.test.ts) 仅直接测试纯函数 `resolveDisplayUsage`，未在并发中断渲染下测试 Hook 包装层；前端测试统一由 MSW Mock 全部会话命令，未覆盖特性裁剪场景。

---

## 四、已核查但未确认为独立缺陷的观察与既有审计校准

1. **全量 IPC 命令名与分层例外复核通过**：
   - 递归扫描 `src/**/*.{ts,tsx}` 全部 **301 个去重 `invoke("...")` 命令名**，与 `src-tauri/src/lib.rs` 的 `tauri::generate_handler!` 注册表逐一比对，在默认特性集下 **0 缺失、0 拼写漂移**。
   - 扫描 `src/` 下所有直接导入 `@tauri-apps/*` 的文件：除 `src/lib/api/*` 与独立入口 `src/tray-panel/api.ts` 外，其余 7 个适配器文件（8 条依赖边：`clipboard.ts`、`frontendLogger.ts`、`modelsDev.ts`、`modelsDevAutoSync.ts`、`updater.ts`、`windowActivity.ts`）均已在 [scripts/layer-exceptions.json](../../scripts/layer-exceptions.json) 中登记并与 `pnpm check:layers` 完全一致。
2. **对历史性能审计文档中 `windowActivity.ts` 焦点重刷假设的校准**：
   - [docs/analysis/performance-functional-audit-2026-12.md](performance-functional-audit-2026-12.md) 曾怀疑 `windowActivity.ts` 在 Tauri 焦点事件中调用 `focusManager.setFocused(true)` 会导致普通切窗产生双倍 `refetchOnWindowFocus`。
   - 本轮结合 `src/lib/windowActivity.ts`、`@tanstack/query-core@5.90.3` 的 `FocusManager.setFocused` 源码及 `tests/lib/windowActivity.test.ts` 核实：`FocusManager` 内部仅在 `this.#focused !== focused` 状态跃迁时触发 `onFocus()`；由于 `windowActivity.ts` 仅在最小化或隐藏时置 `false`、失焦但仍可见时不置 `false`，因此可见窗口下的普通 `Alt+Tab` 切窗在全局 `FocusManager` 中是 **严格的空操作（no-op）**，不会触发全局 Query 重拉（真正存在可见切窗重拉的是绕过 `FocusManager` 自行监听原生 `window` `focus` 的 `useProvidersQuery("dsh")`，已精确归入 **M02-06**）。
3. **跨动作缓存一致性保护设计良好**：
   - `invalidateQueriesAfterChange`（先 `cancelQueries` 再 `invalidateQueries`，丢弃写前在途冷读）、`resetQueriesAfterRestore`（对活跃查询重置重拉、对非活跃查询清空旧数据且不惊群请求）、`useProfileCacheBridge`（基于 `changeId` 去重命令回调与广播事件，且覆盖失败半成品回读）以及 `StackSettingsSheet`（保存 Codex 聚合子代理/审批设置后显式失效 `["providers", "codex", "stack"]`）均已核查确认逻辑严密。

---

## 五、验证记录与模块交接说明

### 5.1 本次实际执行的只读验证

| 验证项 | 执行命令 | 结果 | 耗时 / 备注 |
| --- | --- | --- | --- |
| 模块 02 前端单元与 Hook 集成测试套件 | `pnpm vitest run src/lib/api/model-fetch.test.ts tests/lib/localCache.test.ts tests/lib/settingsApi.test.ts tests/lib/mcpApi.test.ts tests/lib/promptsApi.test.ts tests/lib/sessionsApi.test.ts tests/lib/modelsDevAutoSync.test.ts tests/lib/queryInvalidation.test.ts tests/lib/queryIsolation.test.tsx tests/lib/queryWriteConsistency.test.tsx tests/lib/providerCache.test.ts tests/lib/providerRefresh.test.tsx tests/lib/providerEvents.test.ts tests/lib/keepLastGoodUsage.test.ts tests/lib/usagePolling.test.tsx tests/lib/dshAccountQuery.test.tsx tests/lib/sessionCache.test.ts tests/lib/sessionsQuery.test.tsx tests/lib/windowActivity.test.ts tests/lib/unsavedChanges.test.tsx tests/lib/frontendLogger.test.ts tests/lib/clipboard.test.ts tests/hooks/useTauriEvent.test.tsx tests/hooks/useProfileCacheBridge.test.tsx tests/hooks/useUsageCacheBridge.test.tsx tests/hooks/useUsageEventBridge.test.tsx tests/hooks/useUsageAutoRefresh.test.tsx tests/hooks/useAuthQuotaCache.test.tsx tests/hooks/useScriptUsageIdentity.test.tsx tests/hooks/useSettings.test.tsx tests/hooks/useProxyStatus.test.tsx` | ✅ 通过（31 个文件，341/341 用例全部通过） | 总计 66.13s（用例执行 8.53s） |
| 前端 IPC 命令名与后端注册表交叉核验 | 递归提取 `src/**/*.{ts,tsx}` 全部 `invoke(...)` 命令名比对 `src-tauri/src/lib.rs` | ✅ 通过（301 个命令名全部匹配，0 缺失） | 只读静态核验 |
| 分层检查与全量类型检查基线 | `pnpm check:layers`、`pnpm typecheck`（同一代码基线 `ad1eaa9a` 已实测） | ✅ 通过（0 违规、0 类型错误） | 工作树无任何产品/测试代码改动 |

### 5.2 尚未覆盖的验证范围与后续模块边界

1. **受当前沙盒环境限制未实跑的部分**：真实 Tauri 多窗口（主窗口 + `tray-panel` 独立 WebView）并发事件收发，以及 Windows GNU Rust 测试二进制的进程执行（`0xc0000142 STATUS_DLL_INIT_FAILED`）。
2. **后续模块衔接边界**：
   - 供应商增删改查、预设分类、拖拽排序、通用配置片段、模型测速与端点管理的业务实现细节归入 **模块 03（供应商管理与切换核心）**；
   - 本地代理转发、协议转换、熔断器与故障转移核心细节归入 **模块 04**；
   - MCP、Skills、Prompts、Session Manager、Usage Dashboard、托管账号与 OAuth、同步备份等专项领域逻辑分别归入 **模块 05–12**；
   - 托盘菜单与 `tray-panel` 内部排版交互及深链接协议解析归入 **模块 13**。
