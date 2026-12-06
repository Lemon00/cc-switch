# 模块 03 代码审查报告：供应商、预设与配置档案

- **审查日期**：2026-12-06
- **对应模块地图**：`docs/module-map.md` 第 3 模块「供应商、预设与配置档案」
- **审查范围**：
  - 前端列表、卡片、弹窗与操作编排：`src/App.tsx`（供应商复制/刷新路径）、`src/hooks/useProviderActions.ts`、`src/hooks/useDragSort.ts`、`src/hooks/useLiveEditConflict.tsx`、`src/hooks/useModelMetadataFill.ts`、`src/components/providers/{AddProviderDialog,EditProviderDialog,EditProviderHost,editProviderStore,ProviderList,ProviderCard,ProviderCardActions,presentation}.*`
  - 前端表单、草稿与工具函数：`src/components/providers/forms/{ProviderForm,DshProviderForm,ProviderPresetSelector,OmoFormFields,BasicFormFields,ClaudeFormFields,CodexFormFields,AgyFormFields,OpenCodeFormFields,ClaudeStackModelsField,CommonConfigEditor,EndpointSpeedTest,FetchedModelPicker,presetGroups}.*`、`src/components/providers/forms/hooks/*`、`src/components/providers/forms/helpers/*`、`src/lib/{providerConfig,modelMetadata,schemas/provider}.ts`、`src/utils/{providerConfigUtils,providerCapabilities,providerSort,providerMetaUtils,claudeEditorOverlay}.ts`
  - 前端预设、统一供应商与配置档案：`src/config/{presetIdentity,presetFamilies,presetModelMetadata,codingPlanProviders,codexTemplates,universalProviderPresets,agyProviderPresets,dshProviderPresets}.ts`、`src/components/universal/*`、`src/components/profiles/*`
  - Rust 核心服务、Tauri 命令与 DAO：`src-tauri/src/commands/{provider,profile,omo,model_fetch,custom_icon}.rs`、`crates/cc-switch-core/src/{provider,provider_identity,icon}.rs`、`crates/cc-switch-core/src/services/provider/{mod,catalog,live,claude_direct,claude_editor,codex_direct,codex_editor,agy_direct,universal,endpoints,icon,snippet,reasoning,usage}.rs`、`crates/cc-switch-core/src/services/{profile,omo,model_fetch}.rs`、`crates/cc-switch-core/src/database/dao/{providers,providers_row,providers_seed,universal_providers,profiles,custom_icons}.rs`
- **代码改动**：无（仅输出审查文档）

---

## 摘要

本轮共确认 **11 个问题**，其中 **P1 级 2 个**、**P2 级 6 个**、**P3 级 3 个**。核心风险集中在以下三类：

1. **表单保存与预设切换的静默失效/数据丢失（2 个 P1 + 2 个 P2）**：DSH 预设选择仍按数字下标索引字符串 ID 导致所有 DSH 预设全部失效；`ProviderForm` 未拦截 Codex/Agy/OMO 的非法草稿，且在 `JSON.parse` 失败时静默回退到打开编辑器前的旧快照覆盖用户修改；切换预设时大量高级/覆盖字段未清理，导致跨预设状态泄漏。
2. **多分区拖拽排序与端点管理交互缺陷（3 个 P2）**：`ProviderList` 用单个 `DndContext` 包裹多个语义不同的分区导致拖拽队列/跨分区时悄悄破坏全局 `sortIndex`；`useSpeedTestEndpoints` 遗漏 `agy` 分支导致全部 Antigravity 预设候选端点丢失；`EndpointSpeedTest` 点击取消无法回滚已实时改写的 `baseUrl`。
3. **统一供应商入口/功能错位与后端残留死路径（1 个 P2 + 3 个 P3）**：Antigravity 误露统一供应商入口且面板缺少新建按钮；`update_endpoint_last_used` 与 `snippet::save("omo" | "omo-slim")` 已失去实际持久化/投影效果；`AgyFormFields` 模型拉取缺少竞态序号保护。

> 整体来看，Rust 核心层在并发锁（`lock_settled_blocking` / `lock_native_provider_operations`）、编辑快照冲突检测（`validate_edit_snapshot`）、三方合并（`claude_editor` / `codex_editor`）、原子提交与回滚（`keep_row_if_written` / `OmoService` / `ProfileService`）以及自定义图标解码校验（`icon.rs`）方面设计较为严密，主要缺陷集中在前端表单状态机与历史迁移遗留边界。

---

## 已确认问题清单（按严重程度排序）

### [P1-1] `DshProviderForm.choosePreset` 按数字下标索引字符串预设 ID，导致选择任意 DSH 预设或切换版本全部失效

- **位置**：
  - `src/components/providers/forms/DshProviderForm.tsx:125, 174-196`
  - `src/config/dshProviderPresets.ts:7711`
- **具体表现**：
  - `dshProviderPresets` 已迁移为稳定字符串 ID（例如 `"dsh-cc-switch-aicoming"`），`DshProviderForm.tsx:125` 渲染当前选中预设时也已改用 `findPreset(presets, presetId)`。
  - 但 `choosePreset(id: string)`（第 177 行）仍写成：
    ```ts
    const selected = id === "custom" ? undefined : presets[Number(id)];
    ```
  - 对任何非 `"custom"` 的字符串 ID，`Number("dsh-...")` 恒为 `NaN`，因此 `selected` 恒为 `undefined`。
  - 此外，第 189 行仅读取 `selected?.name` 而未处理 `selected?.nameKey`；提交载荷也未传递 `presetId`、`isPartner`、`partnerPromotionKey`（且 `AddProviderDialog.tsx:280-288` 收集 `endpointCandidates` 时缺少 `dsh` 分支）。
- **潜在影响**：
  - 用户在 DeepSeek Harness「添加供应商」中选择任意预设，或在表单顶部 `PresetBar` 切换套餐/地区版本时，顶部条会显示选中了该预设，但下方整个表单（`providerKey`、`name`、`websiteUrl`、`icon`、`baseURL`、`models`、JSON 配置）都会被清空并回落为空白自定义模板，预设功能完全不可用。
- **现有测试未能拦截的原因**：
  - `tests/components/DshProviderForm.test.tsx` 仅测试了编辑模式（传入 `providerId="existing"`），从未在新增模式下点击预设；`tests/components/DshAddProviderDialog.test.tsx` 仅点击了官方账号入口（`"dsh.account.presetName"`），未覆盖普通 DSH 预设选择。

---

### [P1-2] `ProviderForm` 未阻断 `codexAuth` / `agyConfig` / `codexConfig` 的非法草稿提交，且 JSON 解析异常时静默回退到旧快照导致编辑丢失

- **位置**：
  - `src/components/providers/forms/ProviderForm.tsx:251-269, 1052-1392`
  - `src/components/providers/forms/hooks/useAgyConfigState.ts:194-196`
  - `src/components/providers/forms/helpers/codexFormDraft.ts:119-129`
- **具体表现**：
  - `useAgyConfigState.ts:195` 明确注释假设 `// Do not discard an invalid user JSON draft; submission remains blocked.`；`useCodexConfigState` 与 `codexFormDraft.ts` 也会产出 `codexAuthError`、`codexConfigError`。
  - 但 `ProviderFormFull` 从未解构或调用 `onSubmitReadyChange`（第 251–269 行），也没有在 `handleSubmit` / `performSubmit` 中检查 `codexAuthError`、`codexConfigError`、`envError` 或 `agyConfigError`。
  - 编辑 Codex / Antigravity 专属字段时，`react-hook-form` 的 `values.settingsConfig` 并未随之更新，因此提交时 `providerSchema` 校验的是打开表单时的初始有效 JSON 并直接放行。
  - 进入 `performSubmit` 后（第 1327、1378–1392 行）：
    1. 若 `codexAuth` 或 `agyConfig` 存在 JSON 语法错误，`JSON.parse(...)` 抛出异常并被 `catch` 捕获，代码直接**静默回退为 `values.settingsConfig.trim()`（打开编辑器前的旧快照）**，照常提交保存、关闭弹窗并弹出成功提示；
    2. 若 `codexAuth` 被改写为合法 JSON 但非对象（如 `[]`、`123`），`validateCodexAuth` 虽标记错误，但 `JSON.parse` 成功，非法 `auth` 会直接发往后端；
    3. `codexConfigError` 非空（无效 TOML）时前端同样不拦截，直接发起后端写入。
- **潜在影响**：
  - 用户在 Codex `auth.json` 或 Antigravity JSON 编辑器中多打/少打一个逗号后点保存，系统不仅不提示错误，反而将本次会话中在名称、Base URL、模型列表、TOML 等所有字段上做的合法修改全部静默丢弃并覆写回旧配置，造成静默数据丢失。
- **现有测试未能拦截的原因**：
  - `tests/components/AddProviderDialog.test.tsx` 与 `tests/components/EditProviderDialog.test.tsx` 均完整 mock 了 `ProviderForm`；`tests/hooks/useCodexConfigState.draft.test.ts` 仅验证 hook 内部错误状态，未覆盖 `ProviderForm` 的端到端提交拦截行为。

---

### [P2-1] `ProviderList` 用单个 `<DndContext>` 包裹多分区 `<SortableContext>`，拖拽队列或跨分区/搜索状态下会错误改写全局 `sortIndex`

- **位置**：
  - `src/components/providers/ProviderList.tsx:114-117, 255-261, 551-585`
  - `src/hooks/useDragSort.ts`
- **具体表现**：
  - `ProviderList` 仅在最外层渲染一个 `<DndContext collisionDetection={closestCenter} onDragEnd={handleDragEnd}>`，内部按 `sections` 渲染多个独立 `<SortableContext>`（如故障转移模式的 `queue` 与 `rest`、累加模式的 `added` 与 `available`、聚合模式的 `default`/`members`/`available`）。
  - `handleDragEnd` 来自 `useDragSort(providers, appId)`，始终在未过滤、未分区的全量 `sortedProviders` 上按 `active.id` / `over.id` 查找下标并批量写回全局 `sortIndex`。
- **潜在影响**：
  1. 在故障转移开启的路由视图中，`queue` 分区按故障转移优先级（`switchMode.queue`）排序而非 `sortIndex`；用户在队列内拖拽卡片后，故障转移顺序完全不变、卡片弹回原位，却悄悄修改了其他视图使用的全局 `sortIndex`。
  2. 拖拽卡片靠近分区边界或处于搜索过滤状态时，`closestCenter` 可能命中另一分区的卡片，`handleDragEnd` 会把跨分区或当前被隐藏的中间卡片一并重排，造成视觉弹回且全局排序错乱。
- **现有测试未能拦截的原因**：
  - `tests/components/ProviderList.test.tsx` mock 了 `useDragSort` 与 `useSortable`，未在多分区或搜索过滤场景下触发真实拖拽；`tests/hooks/useDragSort.test.tsx` 仅测单列表无过滤场景。

---

### [P2-2] `useSpeedTestEndpoints` 在 `appId === "agy"` 时恒返回空数组，导致 `agyProviderPresets` 的候选端点全部丢失

- **位置**：
  - `src/components/providers/forms/hooks/useSpeedTestEndpoints.ts:41-104, 150`
  - `src/components/providers/forms/ProviderForm.tsx:2125`
  - `src/config/agyProviderPresets.ts`
- **具体表现**：
  - `useSpeedTestEndpoints.ts:42` 注释表明该分支用于 Claude 与 Gemini/Antigravity，内部（第 62、67、80、89、94 行）也专门读取了 `GOOGLE_GEMINI_BASE_URL` 和 `preset.endpointCandidates`。
  - 但第 43 行实际守卫为 `if (appId !== "claude") return [];`，且 `ProviderForm` 传入该 hook 的 `baseUrl` 是 Claude 专用的 `useBaseUrlState`（在 `appId === "agy"` 时恒为 `""`），未传入 `agyBaseUrl`。
- **潜在影响**：
  - `agyProviderPresets.ts` 中大量预设（如 PackyCode、V-API、RunAPI、Cubence、SSSAiCode、SudoCode 等）配置的 `endpointCandidates` 在 Antigravity 的「端点测速」弹窗中完全不可见，用户打开测速只能看到当前单个输入框中的 URL。
- **现有测试未能拦截的原因**：
  - `tests/components/EndpointSpeedTest.test.tsx` 直接手动传入 `initialEndpoints` 且固定使用 `appId="claude"`，缺少针对 `useSpeedTestEndpoints` 在 `agy` 下的单元测试。

---

### [P2-3] 统一供应商（Universal Provider）在 Antigravity 误露入口、管理面板缺少创建按钮，且空应用与编辑提交状态存在不一致

- **位置**：
  - `src/components/providers/AddProviderDialog.tsx:75`
  - `src/components/universal/UniversalProviderPanel.tsx:66-98, 230-312, 337`
  - `src/components/universal/UniversalProviderFormModal.tsx:185-221, 291-310`
- **具体表现**：
  1. `AddProviderDialog.tsx:75` 定义 `showUniversalTab = appId !== "opencode" && appId !== "dsh"`，在 `agy`（Antigravity）的添加供应商界面暴露了统一供应商入口；但前后端 `UniversalProvider` 仅支持 `claude` 与 `codex`，从 `agy` 创建不会生成任何 `agy` 供应商。同时 `UniversalProviderPanel.tsx:263, 337` 的兜底文案仍残留已退役的 `"Gemini"`。
  2. `UniversalProviderPanel.tsx:281-283` 空态文案引导用户点击「添加统一供应商」，但面板中没有任何新增/创建按钮（`setIsFormOpen(true)` 仅在 `handleEdit` 第 231 行调用）。
  3. `UniversalProviderFormModal` 未校验至少启用一个应用（允许 `claude: false, codex: false` 提交）；编辑模式在传入 `onSaveAndSync` 时仅渲染「保存并同步」（令 `UniversalProviderPanel.handleSave` 的编辑分支成为死代码），未传 `onSaveAndSync` 时提交按钮文案错显示为 `"添加"`。
- **潜在影响**：
  - Antigravity 用户按引导创建统一供应商后在当前应用列表看不到任何结果；从设置页直接进入统一供应商面板且列表为空时无法按提示创建；全关应用保存会产生无任何同步目标的空记录。
- **现有测试未能拦截的原因**：
  - `tests/components/AddProviderDialog.test.tsx:49` 仅参数化测试了 `["claude", "codex"]`，未覆盖 `agy`；`tests/components/UniversalProviderPanel.test.tsx` 始终初始化非空列表且 mock 了 `UniversalProviderFormModal`。

---

### [P2-4] `ProviderFormFull.handlePresetChange` 切换预设时未重置多项高级与覆盖状态，造成跨预设状态泄漏

- **位置**：`src/components/providers/forms/ProviderForm.tsx:1705-1838`
- **具体表现**：
  - 在「添加供应商」中点击「更换」切换预设时：
    - 切回 `"custom"`（第 1709–1733 行）未重置 `localApiFormat`、`localApiKeyField`、`localIsFullUrl`、`claudeReasoningEffort`、`customUserAgent`、`localProxyHeadersOverride`、`localProxyBodyOverride`、`codexFastMode`、`localCodexAnthropicAuthField`、`localCodexImpersonateClaudeCode`、`localCodexMaxOutputTokens`、`selectedCodexAccountId`、`selectedClaudeAccountId`、`selectedAgyAccountId`、`draftCustomEndpoints`、`endpointAutoSelect`。
    - 在两个非自定义预设之间切换时（Claude/Codex 分支）同样未清理 `customUserAgent`、`localProxyHeadersOverride`、`localProxyBodyOverride`、`localIsFullUrl`（Codex 侧）、`localCodexAnthropicAuthField`、`localCodexImpersonateClaudeCode`、`localCodexMaxOutputTokens`、`codexFastMode`、`draftCustomEndpoints`。
- **潜在影响**：
  - 用户先选中一个带有特殊格式/覆盖参数（如 `isFullUrl: true`、`apiKeyField: "ANTHROPIC_API_KEY"`、`impersonateClaudeCode: true`、`maxOutputTokens` 或自定义请求头）的预设，再更换为「自定义」或其他预设，前一个预设的高级配置会静默残留并被写入新供应商的 `meta`，导致后续请求鉴权或协议转换异常。
- **现有测试未能拦截的原因**：
  - 现有 `ProviderForm` 测试均为单次挂载选择单个预设并提交，没有覆盖「选择预设 A → 更换为预设 B / custom → 校验提交载荷无残留字段」的交互流程。

---

### [P2-5] `OmoFormFields` 非法高级 JSON 草稿不拦截保存、`handleImportFromLocal` 闭包依赖遗漏及 Windows 路径截断失效

- **位置**：`src/components/providers/forms/OmoFormFields.tsx:668-680, 801-849, 1132-1139, 1174`
- **具体表现**：
  1. 在 Agent/Category 的 Advanced `<Textarea>` 中输入非法 JSON 后直接点击表单保存，`onBlur` 仅弹错误 toast，而 `ProviderForm` 提交不受阻断，弹窗直接关闭并静默丢弃用户的未生效草稿。
  2. `handleImportFromLocal` 的 `useCallback` 依赖数组（第 843–849 行）遗漏了 `isSlim`、`readSlimLocalFile`、`builtinAgentKeys`；导入本地文件按钮的禁用/加载态（第 1132–1136 行）仅检查 `readLocalFile.isPending`，遗漏 `readSlimLocalFile.isPending`。
  3. 第 1174 行 `localFilePath.replace(/^.*\//, "")` 仅匹配 POSIX `/` 分隔符，在 Windows 反斜杠路径下无法截断目录前缀。
- **潜在影响**：
  - 用户编辑 OMO 高级 JSON 出错时草稿静默丢失；在 OMO Slim 模式下触发本地导入时加载态不显示且可能重复点击，在 OMO 与 OMO Slim 间切换后可能命中陈旧闭包；Windows 用户在界面上看到完整本地绝对路径而非文件名。
- **现有测试未能拦截的原因**：
  - 仓库仅包含 `tests/components/OmoFormFields.mergeCustomModelsIntoStore.test.ts` 测试纯函数，尚无 `OmoFormFields` 组件渲染与交互测试。

---

### [P2-6] `EndpointSpeedTest` 交互期间实时改写父表单 `baseUrl`，点击「取消」不会回滚

- **位置**：`src/components/providers/forms/EndpointSpeedTest.tsx:269-287, 355-357, 373-380, 429-467`
- **具体表现**：
  - `handleSelect`、`handleRemoveEndpoint`、`handleAddEndpoint`（当 `!normalizedSelected`）以及测速自动选中最佳端点（第 356 行）都会立即调用父组件的 `onChange(url)` 改写 `baseUrl`。
  - 但底部「取消」按钮仅调用 `onClose()`，并未记录并在取消时恢复打开弹窗前的原始 `value`。
- **潜在影响**：
  - 用户打开测速弹窗试选节点、运行自动测速或误删当前端点后点击「取消」，预期放弃弹窗内的全部修改，但父表单中的 API 端点 URL 已被永久修改（自定义端点列表未落库但当前 `baseUrl` 已变更，造成预期与实际状态分裂）。
- **现有测试未能拦截的原因**：
  - `tests/components/EndpointSpeedTest.test.tsx` 仅测试了测速竞态归属与编辑模式不重复加载，未覆盖点击「取消」后的状态回滚。

---

### [P3-1] `ProviderService::update_endpoint_last_used` 为无效空操作，且 `get_provider_by_id` 与 `load_providers` 对 `custom_endpoints` 语义不一致

- **位置**：
  - `crates/cc-switch-core/src/services/provider/endpoints.rs:70-90`
  - `crates/cc-switch-core/src/database/dao/providers.rs:254-274, 301-323, 377-379, 459-462`
- **具体表现**：
  - `endpoints::update_endpoint_last_used` 通过 `get_all_providers` 拉取整张应用的全部供应商，在内存中写入 `endpoint.last_used = Some(now_millis())`，再调用 `state.db.save_provider`。
  - 但 `save_provider_in_transaction` 第 378 行会执行 `std::mem::take(&mut meta_clone.custom_endpoints)` 将 `custom_endpoints` 从 `meta` JSON 中剔除，且更新分支（第 415–462 行）完全不写 `provider_endpoints` 表（该表也无 `last_used` 列）；`load_providers` 第 270 行读取端点时恒返回 `last_used: None`。因此 `update_endpoint_last_used` 全程白读全表且不持久化任何数据。
  - 另 `get_provider_by_id`（第 301–323 行）不查询 `provider_endpoints` 表，返回的 `meta.custom_endpoints` 与 `get_all_providers` 不一致。
- **潜在影响**：
  - 每次调用 `update_endpoint_last_used` 都会带来无意义的全表查询与 JSON 反序列化开销，且 `last_used` 字段永久为 `None`；若未来有调用方依赖 `get_provider_by_id` 读取 `custom_endpoints` 将得到空集或历史残留值。
- **现有测试未能拦截的原因**：
  - 现有 Rust 测试未对 `update_endpoint_last_used` 做写入后重读断言。

---

### [P3-2] `snippet::save` 对 `"omo"` / `"omo-slim"` 重写配置文件，但 `OmoService::build_config` 已不再消费通用配置片段

- **位置**：
  - `crates/cc-switch-core/src/services/provider/snippet.rs:53-90`
  - `crates/cc-switch-core/src/services/omo.rs:538-566`
- **具体表现**：
  - `snippet::save` 在保存 `"omo"` 或 `"omo-slim"` 通用配置片段后，专门查询当前激活的 OMO 供应商并调用 `OmoService::write_config_to_file` 重写磁盘配置文件。
  - 但 `OmoService::write_config_to_file` 与 `OmoService::build_config` 仅读取供应商自身的 `agents`/`categories`/`otherFields`，完全不再读取 `db.get_config_snippet(...)`。
- **潜在影响**：
  - 调用 `set_config_snippet("omo", ...)` / `set_config_snippet("omo-slim", ...)` 虽触发了磁盘重写与插件检查，但保存的通用片段内容实际上从未生效，存在接口语义误导与多余 I/O。
- **现有测试未能拦截的原因**：
  - `snippet.rs` 单测仅测 `validate_common_config_snippet`，未覆盖 `snippet::save` 与 `OmoService::write_config_to_file` 的联动结果。

---

### [P3-3] `AgyFormFields.handleFetchModels` 缺少请求序号保护与配置变更重置逻辑

- **位置**：`src/components/providers/forms/AgyFormFields.tsx:72-94`
- **具体表现**：
  - 与 `ClaudeFormFields`（`modelsRequestRef`）、`CodexFormFields`（`fetchModelsSeqRef`）、`OpenCodeFormFields`（`modelFetchGeneration`）不同，`AgyFormFields` 发起 `getAgyModels` 时没有维护请求代数，也没有在 `baseUrl`/`apiKey` 变化或组件卸载时清空 `fetchedModels` 并作废在途请求。
- **潜在影响**：
  - 用户快速修改端点/Key 或关闭表单后，较慢的在途响应返回时会覆盖最新的模型下拉列表，或在卸载后仍弹出成功/失败 toast。
- **现有测试未能拦截的原因**：
  - 仓库中缺少 `AgyFormFields` 单元测试。

---

## 验证结果与未验证边界

- **静态代码审查**：已完成模块 03 全部核心前端组件、表单 hooks/helpers、预设元数据、Tauri 命令、Rust 核心服务与 DAO 的逐文件核查。
- **测试套件运行边界**：
  - 前端 Vitest 套件：当前工作区 `node_modules` 缺失（环境重启后未安装依赖，按「不动工作区代码/依赖」约定未执行 `pnpm install`），因此本轮未能实际运行前端 Vitest 用例；已逐一核对相关测试源码以定位漏测原因。
  - Rust 测试二进制：沿用模块 01/02 的环境边界记录，Windows GNU 编译的测试可执行文件在当前非交互沙盒内启动报 `0xc0000142`（`STATUS_DLL_INIT_FAILED`），未能在沙盒内直接执行。
- **后续回归建议**（进入修复阶段后执行）：
  1. 在 `DshProviderForm.test.tsx` 中补充新增模式下选择 DSH 预设、切换版本、提交载荷的回归测试；
  2. 为 `ProviderForm` 补充 Codex/Agy 非法 JSON 与非法 TOML 阻断提交的组件级集成测试，以及「切换预设后高级字段清零」回归测试；
  3. 为 `ProviderList` 补充多分区（故障转移队列/累加式）与搜索过滤下拖拽行为的测试；
  4. 为 `useSpeedTestEndpoints` 补充 `appId="agy"` 的候选端点收集测试，为 `EndpointSpeedTest` 补充点击「取消」回滚 `baseUrl` 的测试；
  5. 为 `AddProviderDialog` 补充 `appId="agy"` 不暴露统一供应商入口的断言，为 `OmoFormFields` 与 `AgyFormFields` 补充组件交互测试。
