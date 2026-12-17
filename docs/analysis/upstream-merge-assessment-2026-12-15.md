# 桌面与 CLI 上游合入评估及验收清单（2026-12-15）

**先修模型重命名丢配置、AGY 保存回退和分叉用量重复。CLI 最值得做的是会话查询、手动同步用量和按时间查看统计。** 前三项直接影响已有数据；后三项能让没有桌面窗口的用户查到会话、更新账本并核对结果。建议按行为移植，两个上游都不宜整批合并。

## 1. 范围和决策

| 本地参照 | 本次拉取前 → 拉取后 | 规模与边界 |
| --- | --- | --- |
| `../cc-switch-source`（桌面） | `f89bd58e6` → `1c79a9ec867b0aeaa8befa23b16ac3f9641b410f` | 50 个提交，332 个文件，+31,478 / −7,338。包含 `v4.0.55` 及标签后的 **12** 个提交，不能只看发布说明。 |
| `../cc-switch-cli`（独立上游） | `bc8dfab9` → `b8b326f82f80bff6196b5dc602be054244c9d26f` | 27 个提交，290 个文件，+33,901 / −19,020。由 5.11.4 的本地基线更新到 `v5.13.0`。 |
| 本项目 | `decouple-core`，`30f79091ad7c213f2323f3c30423d70e039bfcc9`，1.0.4 | **按本次工作树**，含当时未提交及未跟踪实现和测试（对应实现与测试已提交为 `62add6b3f`）。不是只比较三个 HEAD。 |

本机没有 `../cc-switch-src`，实际同级目录为 `../cc-switch-source`。其 12 月 15 日 16:04 的快进记录正接上上轮评估的 U2，CLI 16:06 的快进也接上[规划中的 C 基线](../development-roadmap-2026-12.md)。两份上游工作树均干净。下次分别从本表的拉取后提交继续查。

范围为原生 Windows、Linux，保留 Claude Code、Codex、OpenCode、DSH、Antigravity（AGY）。按上轮范围包含 AGY 完整功能。按提交清点增量，再核对适用的调用链、当前测试及上轮复核；本次不是对旧清单所有条目的重新验收。除标明实测外均为静态结论；产品建议、外部条件和缺陷分列。

| 批次 | 建议做什么 | 先不带入什么 |
| --- | --- | --- |
| 1 · 防丢数据与误计 | F1、F2 表单保存，U1 分叉用量修正，S1 自动保存顺序 | 不合入 F3，不重写整个表单系统，不替换本地账本 |
| 2 · 兼容性 | A1 AGY 新登录兼容单独验收；C1–C2 Codex 目录和音频，U2 价格别名，T1 托盘额度 | 不顺带迁移账号、不扩大预设或全局更改供应商能力 |
| 3 · 终端日常使用 | K1 只读会话 → K2 显式同步和统计 → K3 只读快照、首屏优化 | 不引入第二个守护进程、第二套数据模型或自动全盘扫描 |

### 合入验收清单

**实施范围调整（2026-12-15）**：不合入 F3 的 OpenCode V1 粘贴兼容，不移除项目已有的旧配置读写。保留 F1 的共享模型编辑保护。K4 仍为可选项。本轮不调整 Codex 客户端守护进程。

勾选表示已验证该条所列结果。S1、A1、T1、K2、K3 已实施，部分实机或性能验收未完成，具体见第 7 节。第 2 至 6 节保留合入前的评估和复现记录；当前命令用法以 [CLI 手册](../cli-tui.md) 为准。

**第一批：保存和计量**

- [x] **F1** OpenCode、DSH 双向重命名冲突均阻止保存；改成唯一 ID 后保存并重开，两行模型的名称、参数都保留。
- [x] **F2** AGY 任一 JSON 编辑器输入错误时，直接保存和二次确认都不提交；修正后网关等同期修改一并生效。
- **F3（排除）** OpenCode V1 粘贴后继续结构化编辑的兼容处理。
- [x] **U1** AGY 父会话两步、分叉新增一步：可追溯的历史误计明细从 5 条修正为 3 条，重复同步仍为 3 条；核对金额和汇总，真实代理记录不变。
- [ ] **S1** 快速开启再关闭自启，或第一次保存失败、第二次成功，重载后界面、文件和系统开关均与最后一次成功操作一致。

**第二批：兼容性**

- [ ] **A1** 单独验证 AGY 新旧登录模式、切换失败和重启恢复。授权中心、卡片、额度与终端身份一致；无法确认时显示未知。
- [x] **C1** Codex 用户消息和工具结果中的扁平、嵌套音频都能正确转换，出站数据、格式和顺序一致。
- [x] **C2** 仅在原生 Responses 且官方目录原有 `persistent` 时保留一项，重复编辑不增加副本，Chat 不新增该档位。
- [x] **U2** 精确匹配和自定义价优先于别名回退；同一批记录连续两次重算，金额一致。
- [ ] **T1** Claude 下的 Codex OAuth 卡与托盘显示同一账号额度；切换后迟到的旧响应不覆盖当前账号。

**第三批：终端功能**

- [x] **K1** 只读查询仅遍历获准应用，分页无重漏，同 ID 多来源要求明确选择；恢复命令只打印、不执行。
- [ ] **K2** 显式同步能区分成功、跳过和失败，桌面与 CLI 并发同步不重复计量；按日、近 7 天、近 30 天查询均不触发写入。
- [ ] **K3** 同库、同会话样本顺序测量优化前后的冷启动、热启动、首屏时间和子进程数，确认只读快照与原查询结果一致。
- [ ] **K4（可选）** 覆盖 AGY 目录后，桌面和终端读写同一位置；清空设置恢复默认，不自动迁移旧数据。

## 2. P1：配置、计量和调用

### F1 · OpenCode 和 DSH 的重名操作会丢掉一条模型配置

桌面 `6edfdddcd`。本地的实际结果比上游提交说明中的“改名回退”更严重。[输入框](../../src/components/providers/forms/OpenCodeFormFields.tsx#L78)失焦才提交非空 ID；[重命名函数](../../src/components/providers/forms/OpenCodeFormFields.tsx#L446)逐项复制到新对象，未检查目标键是否存在。[DSH 表单](../../src/components/providers/forms/DshProviderForm.tsx#L328)也复用它。发生冲突后，一项已在表单状态中被覆盖；此时保存就会把缩减后的映射交给后端。

**函数级实测**：用 TypeScript AST 从当前源码提取 `handleModelIdChange`，传入有序的 `A:{name:alpha}, B:{name:beta}`，捕获 `commitModels`。A→B 得到仅 `B:beta`；B→A 得到仅 `A:beta`；A→C 保留两项；A→空未提交。没有操作真实配置。两种改名方向都会把两行变成一行，且后一行内容胜出。

建议保留非法草稿并阻止保存，键入、失焦、Enter、下拉选取统一校验；删除冲突项后才允许提交。对两种表单都测从编辑到保存、重开后的模型数、名称和参数。现有 [OpenCode 表单测试](../../tests/components/ProviderForm.opencodeNative.test.tsx)主要验证供应商 ID、包和声明格式，不能拦截模型键相撞。

### F2 · AGY 配置写错时仍可提交旧值

桌面 `fe15958fa`。编辑有效卡，修改网关，再在 `settings.json` 输入未闭合的 `{`。该编辑器和下方的全局 `config.json` 是[两个不同输入](../../src/components/providers/forms/ProviderForm.tsx#L2247)。[Hook](../../src/components/providers/forms/hooks/useAgyConfigState.ts#L149)只记录错误；[提交前检查](../../src/components/providers/forms/ProviderForm.tsx#L1063)校验的是 `agyLiveConfig` 和网关。解析 `agyConfig` 失败时，[保存分支](../../src/components/providers/forms/ProviderForm.tsx#L1413)退到 `values.settingsConfig`，本轮组装的其他修改也没进入结果。旧值合法时，调用方收到的仍可能是有效配置。

建议按提交瞬间的两个 JSON 文本分别校验对象类型，解析失败保留草稿且不调用保存，二次确认也走同一检查。现有 [AGY 表单测试](../../tests/components/ProviderForm.agyLogin.test.tsx)主要覆盖登录、默认地址和缺 Key，需增加坏 JSON、合法非对象、同改网关、修正后原值和新值的对照。不要只检查错误文案存在。

### U1 · AGY 分叉会话导出已有 token 的父步骤时重复计量

桌面 `4ca942101`。父会话有两步，分叉后复制这两步并新增一步，三个分叉步骤都带 token。正确合计是 **3 次**。本地[导入器](../../crates/cc-switch-core/src/services/session_usage_agy.rs#L110)将有计数的步骤放进 `counted`；[原生库补记](../../crates/cc-switch-core/src/services/session_usage_agy/native_models.rs#L311)先跳过 `counted`，后面才比较 `source_session`。而[导出行](../../crates/cc-switch-core/src/services/session_usage_agy.rs#L305)直接用当前会话和步骤号组成 ID。两份父步骤因会话不同不会撞 ID，按该输入可形成 **5 条**。这是静态推导，未在本地数据库执行该构造。

建议移植来源核对、游标版本升级、旧行修正和防重导记录四部分。仅在来源可确认时处理 `agy_session`，保留真实代理行；原生库暂不可读要能重试。只有移除、没有新增时也要刷新统计。已有[零 token 历史测试](../../crates/cc-switch-core/src/services/session_usage_agy.rs#L640)中的分叉行不含计数，走的是另一分支。直接借上游 `forked_transcript_steps_with_exported_tokens_are_skipped_and_self_healed`：先有日志、后有原生库，5→3，再移走原生库和重复同步仍为 3；另测金额、同 ID 代理行不变和已归档数据。上游清明细不等于已更正汇总，已归档部分需单独判定。

### F3 · OpenCode V1 直接粘贴和结构化编辑各读一份状态（本轮排除）

桌面 `491dafd30`。在没有模型的 V1 自定义卡中粘贴 `{"npm":"@ai-sdk/openai-compatible","models":{"m":{}}}`。[JSON 编辑器](../../src/components/providers/forms/ProviderForm.tsx#L2293)只更新[表单字符串](../../src/components/providers/forms/ProviderForm.tsx#L447)，[V1 保存条件](../../src/components/providers/forms/ProviderForm.tsx#L1153)却检查旧的 `opencodeNpm`、`opencodeModels`。可能仍提示缺模型；随后从结构化区域加模型，[写回](../../src/components/providers/forms/hooks/useOpencodeFormState.ts#L150)还可能覆盖粘贴内容。

现有完整配置粘贴用例走 `providers.<id>` 的 V2 分支。补 V1 单条和 `provider.<id>` 全量配置、非内置 npm 包、错误 JSON 修复、粘贴后再编辑及其他供应商不变。校验以将保存的声明为准，保留未完成的请求头和扩展字段，不把 V1 转成 V2。

### S1 · 快速反向切换时，保存值与系统开关可能不同步

桌面 `2a11f8b85`。本地已经是[只发更新字段](../../src/hooks/useSettings.ts#L175)、[后端合并](../../src-tauri/src/commands/settings.rs#L114)，不应引回上游全量保存。剩下的是副作用顺序：[通用页](../../src/components/settings/sections/GeneralSection.tsx#L174)允许连续操作。初始自启为关，第一次开，缓存刷新前又关，两次回调都可能捕获旧值“关”。即使补丁依次成功，第二次也会因等于旧值跳过系统调用，第一次仍调用开启。[失败回滚](../../src/components/settings/SettingsPage.tsx#L312)也未判断是否有更新的同字段操作。

建议串行处理同一设置的持久化和副作用，以上一次确认值作比较，失败不能阻塞后续任务或覆盖较新的草稿。现有 [Hook 测试](../../tests/hooks/useSettings.test.tsx)有单次保存和插件失败，需用可控延迟测开→关、先失败后成功、跨入口修改及重新加载，检查最终文件、系统状态、缓存与界面。Claude 初次安装提示也使用旧值比较。未在本机切换真实系统开关。

### C1 · Codex 转 Chat 时会漏掉扁平音频附件

桌面 `8a7606421`、`ab1ef8432`。输入 `{"type":"input_audio","audio_url":"data:audio/wav;base64,UklG"}` 时，[用户消息转换](../../crates/cc-switch-core/src/proxy/providers/transform_codex_chat.rs#L1967)只取嵌套 `input_audio`，[工具结果识别](../../crates/cc-switch-core/src/proxy/tool_media.rs#L418)也只认对象。文本可以正常到达而附件没有按音频发送。[通用目录生成](../../crates/cc-switch-core/src/codex_config.rs#L1404)只按图片能力生成输入类型；不能由部分厂商目录保留声明反推所有路径都支持。

一起移植显式音频声明、元数据填充、用户和工具共用的转换。用合成数据检查出站 JSON 中的 `data`、`format` 和顺序，兼容已有嵌套形式；空数据、远程地址和不支持的格式不当成成功转发。已有图片、文件和嵌套音频用例没有验证该扁平形状。无需恢复已裁剪的 MiMo 预设。

### C2 · 覆盖推理档位会丢掉官方目录的持续模式

桌面 `1c79a9ec8`，在发布标签之后。若匹配到的官方条目带 `persistent`，用户在模型行选择普通档位后，[目录生成](../../crates/cc-switch-core/src/codex_config.rs#L3028)调用[整表覆盖](../../crates/cc-switch-core/src/codex_config.rs#L1468)，该特殊项随之丢失。只对原生 Responses 且官方条目本来就有的情况补回一次；[从目录恢复](../../crates/cc-switch-core/src/codex_config.rs#L3557)时不把它当作用户手填档位。不要扩展到 Chat：两条链路对关闭思考的解释不同。

用带与不带 `persistent` 的固定官方目录测试，比较直连、路由、聚合、Chat 以及再次编辑保存后的产物。已有[单行档位测试](../../crates/cc-switch-core/src/codex_config.rs#L5013)验证用户覆盖，不足以说明目录专属项得以保留。

### U2 · 部分模型 ID 无法按基础型号计价

桌面 `5c494729b`。例如本地[价格种子](../../crates/cc-switch-core/src/database/schema.rs#L2261)有 `deepseek-v4.1-flash`，没有 `deepseek-v4.1-flash-1017`；[日期清理](../../crates/cc-switch-core/src/database/usage.rs#L3178)不去掉四位尾号，[前缀查询](../../crates/cc-switch-core/src/database/usage.rs#L3013)也不是从长 ID 倒找短 ID。未配置自定义价且没有其他可用计价字段时，该请求查不到基础价格，费用可能显示为零。

先支持已知 DSH 快照，再给 `glm-5p3` 和 `minimax/m3.1-flash` 增加受限的精确候选。直接命中和自定义价优先，不能笼统剥掉四位数字或误用同名前缀的更长型号。对照[查询候选](../../crates/cc-switch-core/src/database/usage.rs#L3042)、会话导入、在线记录和历史重算；重算两次结果一致。此项只确认匹配规则，不给外部价格背书。

## 3. 兼容性与体验

### A1 · P1 兼容性，独立批次：AGY Unified Google Session

桌面 `869907db5`、`464326c5d`。本地[登录探测](../../src-tauri/src/services/agy_account/acp_login.rs#L150)以 ACP 路径为主，[登录存储](../../src-tauri/src/services/agy_account/keychain.rs#L66)按原有单一来源工作。上游新增统一会话识别和新登录入口。若原生客户端使用新会话，本地未必识别当前登录，可能让账号显示、额度和实际生效账号不一致。**确认的是代码兼容缺口，未确认用户机器正使用此模式。**

分两步：先识别版本能力和当前生效身份，不能确认时标明未知；再做经确认的登录与切换。保留本地网关限制、取消、超时、未完成状态与重启恢复。模拟新旧模式、升级、目标登录不完整、切换失败、查询中切号和重启；验收授权中心、卡片、额度与终端最终身份一致。上游这两个提交不能自动解决上轮所有账号问题。

### P2：可独立选取的小改动

| 编号与来源 | 触发条件、本地证据及验收 |
| --- | --- |
| T1 托盘额度 `4502c0372` | [Claude 预设](../../src/config/claudeProviderPresets.ts#L926)有 Codex OAuth 卡，[卡片](../../src/components/providers/ProviderCard.tsx#L197)跨应用识别，而[托盘](../../src-tauri/src/tray.rs#L937)只在 Codex 分支映射托管账号。Claude 下会缺少对应额度。测试绑定、默认、无账号、禁用、聚合成员和切号迟到响应；无账号不能误读 Claude 订阅。现有托盘用例分开测两类卡。 |
| T2 额度到期 `a155cc432` | [分档提示](../../src/components/SubscriptionQuotaFooter.tsx#L117)提前生成字符串，[子组件时钟](../../src/components/quota/QuotaLines.tsx#L201)更新不保证父级重算。让到期行、分档提示用同一时钟；假时钟跨过到期点，验证无网络刷新也更新，卸载停止计时。 |
| C3 Linux 内置 CLI 版本 `eaecd437f` | 本地[可找到可执行文件](../../crates/cc-switch-core/src/codex_config.rs#L2197)，但[桌面版本收集](../../crates/cc-switch-core/src/codex_config.rs#L1790)未包含 Linux。仅安装桌面版、升级后无新会话时，[官方目录选版](../../crates/cc-switch-core/src/services/provider/codex_official_models.rs#L154)可能沿用旧值。复用限时探测，验证无 PATH、超时、非零退出及旧缓存回退。 |
| F4 提交前集中报错 `7b88b07cc` `85febea07` `344071905` `019dfc0e9` `4096ec373` | 本地 Codex 有延迟校验，且[后端编辑器](../../crates/cc-switch-core/src/services/provider/codex_editor.rs#L347)会解析 TOML，不能断言坏 TOML 一定落盘。借即时检查、一次列全错误、聚焦首错、明确区分阻断与可确认项；模型上限输入只在有对应字段时统一。测刚输入即保存、确认框、中文输入法及无效小数。 |
| T3 复制与外链 `b038bf805` `c340c40d1` `decad5a33` | [会话命令](../../src/components/sessions/SessionManagerPage.tsx#L325)、[提示词](../../src/components/prompts/promptUtils.tsx#L101)、[安装命令](../../src/components/apps/useToolManagement.ts#L489)、[未生效字段](../../src/components/providers/forms/InactiveFieldsPanel.tsx#L65)和[切换错误](../../src/lib/query/mutations.ts#L238)仍直接用浏览器剪贴板；[供应商](../../src/components/providers/forms/shared/ApiKeySection.tsx#L74)和[汇率](../../src/components/usage/UsageDisplaySection.tsx#L379)有新窗口链接。统一走本地宿主接口，验证复制失败反馈、真实 WebView 打开外部浏览器及失败处理。 |

### 按条件采纳，不列为已确认线上故障

- **旧库空值 `1a3041341`**：上游改的是按应用表重建，本地[迁移](../../crates/cc-switch-core/src/database/schema.rs#L866)对已有 `app_type` 的表直接跳过。另一个可达边界是旧单行表 `id=1` 的地址、超时等存在 NULL 时，非可空读取会失败，`optional()` 只处理没有行。借空值夹具，按本地默认值逐列处理；保留合法的 0，不伪造主键。不能照搬上游建表 SQL 或断言所有升级都会失败。
- **原生搜索策略 `e313900de`**：本地[规则](../../crates/cc-switch-core/src/codex_config.rs#L56)仍按 MiniMax、GLM 等前缀禁用。上游移除部分前缀，加入 TeleAI 等域名。先区分原生 Responses、Chat、聚合转发和用户显式关闭，再用实际支持的端点核验；不根据提交说明全局开关能力。
- **应用管理 `4da6f08a5`**：本地[已有多副本展示](../../src/components/apps/AppsPage.tsx#L684)。值得新增的是显示“CC Switch 实际会调用哪一份”、显式选择首选路径及失效回退。要求版本检查、登录、启动、恢复统一解析；先不引入整套安装器和卸载操作。授权中心排序与隐藏 `f9cd0c736` 为低优先级，隐藏不应影响授权和路由。

## 4. CLI 有什么值得合入？

**有。只选一个功能就做 K1；只看这次新增的代码，就先取 K3 的只读快照思路和 K4 的 AGY 目录配置。** 用 `git ls-tree` 核过旧基线：会话命令、用量面板、单次启动和非交互供应商输入在 `bc8dfab9` 已有。本次主要是 5.12 系列的性能与一致性改进、5.13 的 AGY 接入和修正。下面把二者分开，避免把旧功能误报为新版本首发。

### K1 · 首选：终端查会话，先做只读

上游 `src-tauri/src/cli/commands/sessions.rs` 有 list、show、messages、search、resume、delete、sync-usage；`ab11a410` 优化首尾读取、冷启动和分页清单，`0456fa80`、`2e65a2ef` 增加并修正 AGY。当前[命令入口](../../crates/cc-switch-cli/src/main.rs#L69)没有 sessions；[核心会话管理](../../crates/cc-switch-core/src/session_manager/mod.rs#L71)已有按应用扫描、加载消息、读取完整记录等能力，[首尾读取](../../crates/cc-switch-core/src/session_manager/providers/utils.rs#L161)也已存在。功能缺口主要在终端入口、选择规则和大历史的读取成本。

建议第一版接口如下，**均为拟议命令，不是当前用法**：

```text
cc-switch-cli --app codex sessions list --limit 20 --json
cc-switch-cli --app agy sessions search <关键词> --json
cc-switch-cli --app codex sessions show <会话ID> --json
cc-switch-cli --app codex sessions resume <会话ID> --print
```

- 列表只输出摘要，搜索先限元数据，正文显式读取且有上限。`resume --print` 只给出可用客户端的恢复命令，不执行；不支持恢复时明确说明。删除和跨会话正文索引另案。
- 沿用[白名单](../../crates/cc-switch-core/src/frontend_apps.rs#L36)和 [JSON 救援入口](../../crates/cc-switch-cli/src/rescue.rs#L62)。CLI 默认 Codex、AGY，TUI 默认五应用；`--all` 也只能遍历本入口获准的应用。同 ID 有多个来源时不能自动选第一条。
- 测试多目录重名、历史文件被换掉、末行不完整、应用切换后旧结果返回、超长消息、分页无重漏及无数据库时的纯会话查询。先用现有扫描器实现入口；如首屏仍需全量扫描，不能把输出截断当成扫描成本已下降。

### K2 · 第二步：手动同步用量和按时间统计

上游 `sessions.rs:519`、`cli/tui/data.rs:433,1407`、`cli/tui/app/content_usage.rs`，结合 `ff1ea85e`、`2541f901`。本地[TUI](../../crates/cc-switch-cli/src/tui/data.rs#L138)已有当前应用全期汇总和每页 50 条请求；[帮助](../../crates/cc-switch-cli/src/tui/ui/editing.rs#L192)明确不扫会话。`proxy usage on` 是代理记录开关，不是导入历史。无桌面进程时，单靠翻页不能补记客户端日志。

建议加 `sessions sync-usage --json` 和 `usage summary --range today|7d|30d --json`，TUI 增加时间范围、模型和供应商分组、最后同步结果。前者是显式写操作，分别返回导入、跳过、失败和部分成功；后者只查询已有账本，不触发回填。复用[同步服务](../../crates/cc-switch-core/src/services/session_usage.rs#L134)和[统计 DAO](../../crates/cc-switch-core/src/database/usage.rs#L1291)，不在 CLI 重写 SQL。

**实施前提**：`sync_all_unlocked` 会扫五应用，调用方须持进程内锁，不能直接接到单应用命令。提取按授权范围选择的核心入口，验证 GUI、CLI 不同进程同时同步、重复同步、归档、时区日界线和价格重算。先处理 U1；上轮 DSH 不同 ID 的失败场景，本地[匹配逻辑](../../crates/cc-switch-core/src/database/usage.rs#L741)已有新的排除条件，本次未复跑[该核心测试](../../crates/cc-switch-core/src/database/usage.rs#L3657)，不沿用旧失败也不宣布修好。

### K3 · 这次更新中优先借的性能改进

| 来源 | 本地情况与取舍 |
| --- | --- |
| `7bba1082` `37b40efd` `a4ad1d2f` | [TUI](../../crates/cc-switch-cli/src/tui/mod.rs#L1069)先开库、[初始化出站 HTTP](../../crates/cc-switch-cli/src/main.rs#L727)，再建终端；后续动作已经有 worker。[首页和路由页](../../crates/cc-switch-cli/src/tui/data.rs#L158)还会启动 `proxy show` 子进程，经过[控制锁和完整初始化](../../crates/cc-switch-cli/src/main.rs#L917)。优先把状态查询提为宿主可共用的只读快照，区分进程运行、监听就绪和客户端接入。再考虑延后网络初始化，保留首次网络请求使用已保存出站代理的约定。 |
| `ab11a410` `2541f901` | 取分页清单、按需加载和窄字段解析思路。本地[Codex 游标](../../crates/cc-switch-core/src/services/session_usage_codex.rs#L691)和[公共游标](../../crates/cc-switch-core/src/services/session_usage.rs#L73)已有批量读取。不能回退分叉、压缩、失败请求、首字和重放处理。 |
| `a7e186a7` `ff1ea85e` | [SSE 缓冲](../../crates/cc-switch-core/src/proxy/sse.rs#L374)已有延迟压缩，优先借分片一致性测试。定价快照和回填跳过条件先测收益；要覆盖同连接写、另一个进程改价、回滚、整库恢复和查无价格后的补录。不能让旧快照继续计费。 |

验收要用同一份隔离库、同一批会话顺序比较冷启动、热启动、首屏时间、子进程数和结果一致性。`version`、`config path` 早已提前返回，部分救援命令也已有[只读开库](../../crates/cc-switch-cli/src/rescue.rs#L77)。本轮没有测加速比。

### K4 · AGY：新增目录能力，保留本地切换语义

- **可选新功能**：`85a348bd`、`2e65a2ef` 的 `agy_config.rs` 和 TUI 设置允许覆盖 AGY 目录。本地[路径定义](../../crates/cc-switch-core/src/agy_config.rs#L30)使用默认根，[目录覆盖](../../crates/cc-switch-core/src/settings.rs#L1489)明确排除 AGY。多套安装或自定义目录用户有收益。先统一根目录、CLI 子目录和共享配置目录的含义，再让桌面、CLI、MCP、技能、提示词、会话、用量和诊断共用；只改 TUI 会造成读写两套目录。验收默认、覆盖、清空恢复及不迁移旧数据。
- **不重复接入**：本地已经有 [AGY 切换和绑定检查](../../crates/cc-switch-cli/src/main.rs#L1118)、[独立启动投影](../../crates/cc-switch-cli/src/main.rs#L1291)、[TUI 启动与切换分离](../../crates/cc-switch-cli/src/tui/mod.rs#L847)、[AGY 路由](../../crates/cc-switch-core/src/proxy/handlers.rs#L4684)、[MCP 校验](../../crates/cc-switch-core/src/mcp/agy.rs#L15)和[会话 WAL 变更识别](../../crates/cc-switch-core/src/session_manager/providers/agy.rs#L608)。`Enter` 启动，`u` 确认切换；[旧说明](../cli-tui.md)仍有 AGY 不接入路由的描述，应随实施更新。不要用上游临时目录清理替换本地按卡持久化的会话目录。
- **优先借测试**：`2e65a2ef` 的 `tests/proxy_agy.rs`、`mcp_commands.rs`、`deeplink_import.rs`、`provider_add_noninteractive.rs` 可转成热切换、请求方法保持、失败记录、非法 MCP 不改状态、深链接声明往返和终端输入校验。上游跨来源去重依赖特征匹配；本地[取原生步骤 ID](../../crates/cc-switch-core/src/proxy/providers/agy.rs#L131)、[无 ID 成功行交给会话导入](../../crates/cc-switch-core/src/proxy/response_processor.rs#L945)、[同 ID 代理记录替换会话行](../../crates/cc-switch-core/src/proxy/usage/logger.rs#L169)。不能直接叠加上游模糊匹配。U1 是父子会话间重复，和代理对账是两个问题。

### 其他终端候选

| 建议 | 理由与边界 |
| --- | --- |
| 第二梯队：`provider list/current --json`、模型发现、非交互新增 | 上游 `cli/commands/provider_inspect.rs`、`provider_input.rs` 值得借鉴。本地普通 CLI 以表格为主，TUI 已有模型发现和编辑。先给脚本稳定的 ID、当前状态和错误码，再做从文件或标准输入导入、预览、确认；走现有 core 校验和冲突处理。 |
| 第二梯队：多应用 `run` 或 `start --dry-run` | 借上游 `cli/commands/start.rs` 的选择器和预览体验，服从[项目启动规划](../development-roadmap-2026-12-v2.md)及本地 [Codex 终端投影](../../crates/cc-switch-core/src/services/provider/codex_terminal.rs#L61)。不把临时文件等同于完整隔离；先验双实例、退出清理、原配置不变。 |
| 小功能：命令补全、深链接预览 | 只生成当前平台和本地命令支持的补全内容。深链接先提取桌面与 CLI 可共用的解析和预览，再考虑确认导入。不能绕开应用范围和现有用户确认。 |
| 保留本地方案 | 已有诊断、计划恢复、故障转移、路由策略和模型档案。上游 schema 31，本地 [schema 26](../../crates/cc-switch-core/src/database/mod.rs#L61) 且[拒绝过新版本](../../crates/cc-switch-core/src/database/schema.rs#L49)。不共用可写库做试验，不照搬整库保存、上游 daemon、发布脚本或通用模板。 |

## 5. 增量提交索引

每个提交按主要去向列一次，混合提交只选对应行为。这里的“已有”表示找到功能路径，不等于所有分支验收通过。

### 桌面：50 个

| 去向 | 提交 |
| --- | --- |
| F1–F4 表单改名、V1 粘贴、配置校验和错误反馈 | `6edfdddcd` `491dafd30` `fe15958fa` `4096ec373` `7b88b07cc` `85febea07` `344071905` `019dfc0e9` |
| U1–U2 分叉计量、价格别名 | `4ca942101` `5c494729b` |
| S1 自动保存；A1 登录兼容与测试辅助代码 | `2a11f8b85` `869907db5` `464326c5d` |
| C1–C3 音频、推理档位、Linux 版本 | `8a7606421` `ab1ef8432` `1c79a9ec8` `eaecd437f` |
| T1–T3 托盘与额度、复制、链接 | `4502c0372` `a155cc432` `b038bf805` `c340c40d1` `decad5a33` |
| 按条件：旧库、搜索、应用副本、授权中心布局 | `1a3041341` `e313900de` `4da6f08a5` `f9cd0c736` |
| 已有对应处理：[PowerShell 路径转义](../../src-tauri/src/commands/misc.rs#L2597)、[交互冷启动优先于静默](../../src-tauri/src/lifecycle.rs#L281) | `253a49e7e` `ccccbbddf` |
| 跳过：已裁剪预设，不随通用功能恢复 | `caf0508ca` `8a1297404` `ab1e2af67` |
| 跳过：非保留应用、独立插件市场 | `ae7cc91ee` `ff796d8a2` `4af308d1f` `7cb3ace1a` `cef52bfce` |
| 仅作说明参考：上游 README、手册及指南 | `14bb71e43` `99ac0b5bf` `913099eda` `ac5669815` `ebcc4ec32` `34a2c7312` `f398fbbee` `77e94a2dd` `3f1e6f309` |
| 跳过：语言维护、赞助、版本和发布说明 | `ff3d1ff9b` `e8fe1baf2` `26f884d58` `da9dc3a5e` `82082b4c3` |

F2 所在的混合提交只取缺失部分。[OpenCode 和 DSH 的模型探测](../../src/components/providers/forms/OpenCodeFormFields.tsx#L344)已传协议和自定义请求头；AGY 拉取成功弹窗可顺手去掉重复提示。上游倍率输入不单独搬，本项目[计量测试](../../crates/cc-switch-core/src/proxy/response_processor.rs#L2284)明确忽略旧倍率及供应商覆盖，单加控件会造成设置看似生效。

### CLI：27 个

| 去向 | 提交 |
| --- | --- |
| K1–K3 性能与快照，按热路径选取 | `7bba1082` `ab11a410` `ff1ea85e` `37b40efd` `a4ad1d2f` `2541f901` `a7e186a7` |
| K4 AGY 目录、入口、扩展、代理、会话和回归夹具 | `85a348bd` `26e34f5a` `4de502f1` `0456fa80` `2e65a2ef` |
| 借属性测试、失败样例缩减和发布二进制验证思路；不直接引入 Z3 工具链及上游项目专用脚本 | `a0c8aab9` `57cb01e0` `3c247a3a` |
| 不整包迁移：旧桌面版本同步、架构重构和存档改动；上轮复核已记录 WebDAV 断线与发布确认用例。对照失败恢复测试，不能以补丁同源断言全面等价 | `bf7d1490` `c6b1ec7d` `6d8de89f` |
| 跳过上游协作约定、预设、赞助、发版 | `f75921db` `d522902d` `6a052673` `af28161e` `fbe0629b` `4c10bccf` `73160cc5` `3e85e9a2` `b8b326f8` |

## 6. 合入前的验证和限制

- **来源核对**：两份本地 `reflog`、`log`、`diff --shortstat`、相关提交补丁、旧基线命令树、当前源码和测试。下列命令可按相同范围复查。未拉取远端，结论针对上述本地快照。
- **函数复现**：F1 的四组输入直接运行当前 TSX 中提取的函数，确认碰撞后丢行。没有模拟浏览器事件或写入真实配置。
- **前端定向**：原生 Windows，Vitest 9 个文件、85/85 通过，28.05 秒。覆盖设置、OpenCode、AGY 和 Codex 表单的现有断言；新增触发场景不在这 85 项里。
- **CLI 二进制单测**：Windows GNU，独立 `CC_SWITCH_TEST_HOME`、离线、单线程。首次在 `ring` 原生编译阶段失败；按[GNU 指南](../windows-gnu-build.md)设置 `D:\msys64\ucrt64\bin` 工具路径、可写的 `target/tmp` 临时目录后复跑，构建 6 分 08 秒，**48/48 通过**，0 忽略、0 过滤，用例执行 18.98 秒。含上轮未过的 `aggregation_navigation_filters_members_and_confirms_mode_changes`，当前断言含 AGY 的 `u` 键切换确认。core 作为依赖编译有 3 条弃用及 1 条未使用函数警告，不代表 core 单测已跑。
- **未做**：未修改业务代码、测试和配置，未合并提交。未跑 core 和桌面 Rust 单测、CLI 集成、前端全量、类型检查、生产构建、真实桌面与 Linux 验收、线上账号或供应商能力验证。未复跑上轮其余失败项。实施时按[测试指南](../testing.md)先做触发场景回归，再跑受影响模块和完整回归。

```powershell
git -C ../cc-switch-source log --reverse --format='%h %s' f89bd58e6..1c79a9ec8
git -C ../cc-switch-cli log --reverse --format='%h %s' bc8dfab9..b8b326f8
pnpm vitest run tests/hooks/useSettings.test.tsx tests/hooks/useSettingsForm.test.tsx tests/hooks/useOpencodeFormState.test.tsx tests/components/ProviderForm.opencodeNative.test.tsx tests/components/modelMetadataFill.test.ts tests/components/ProviderForm.codexCatalog.test.ts tests/components/ProviderForm.codexReasoning.test.ts tests/hooks/useCodexConfigState.catalog.test.ts tests/components/ProviderForm.agyLogin.test.tsx --reporter=dot
# 先按测试与 GNU 指南设置隔离目录、编译工具及临时目录
cargo +stable-x86_64-pc-windows-gnu test --offline --locked --manifest-path crates/cc-switch-cli/Cargo.toml --bin cc-switch-cli -- --test-threads=1
```

## 7. 实施与验收（2026-12-15）

按行为移植到当前工作树。保留原有旧配置读写，不增加 OpenCode V1 粘贴兼容（F3）。未实施可选的 AGY 自定义目录（K4），也未引入第 3、4 节其余候选。下列结果来自原生 Windows 隔离测试。

### 保存、计量和兼容性

| 项目 | 已验证的行为与边界 |
| --- | --- |
| F1 | [共享编辑器](../../src/components/providers/forms/OpenCodeFormFields.tsx)保留未提交的 ID 草稿，空值和冲突不能覆盖原行。[表单测试](../../tests/components/ProviderForm.opencodeNative.test.tsx)覆盖 OpenCode、DSH 两个改名方向、修正后保存并重开、删除冲突目标；旧用例只检查供应商 ID 和声明格式。 |
| F2 | 保留已有的双 JSON 对象校验。[新增回归](../../tests/components/ProviderForm.agyLogin.test.tsx)覆盖打开确认框后任一编辑器变坏，以及修复后同时提交环境变量、网关模型、默认模型和两份 JSON；旧用例未在确认前改变草稿。 |
| U1 | [AGY 同步](../../crates/cc-switch-core/src/services/session_usage_agy.rs)按原生来源纠正有计数的分叉步骤。先导出、后补原生库，明细 5 → 3，费用降至原来的 60%。重复同步及修正后归档未复活，真实代理记录保留。旧用例的父步骤没有 token，未走此路径。**修正前已归档且只剩汇总的历史金额无法按单条来源反扣。** DSH 不同请求 ID 的跨来源去重回归也已通过。 |
| S1 | [设置保存](../../src/hooks/useSettings.ts)串行执行自动保存、手动保存和系统调用。用延迟及失败模拟覆盖快速反向切换、旧失败不覆盖新草稿、自启失败只补偿该字段及手动重试。没有修改真实系统自启注册。 |
| A1 | [AGY 登录](../../src-tauri/src/services/agy_account/acp_login.rs)优先探测 `login --no-browser`，兼容 `acp --login`；按统一会话标志选择存储。覆盖 Windows 安装升级后重新探测、分段提示、切换失败、取消、重启恢复和额度查询期间切号。未进行真实 Google 授权、系统钥匙串或跨界面身份实测。 |
| C1、C2 | 用合成请求检查用户、工具结果两种音频结构和异常输入；目录只保留声明的音频能力。用固定官方目录验证原生 Responses 覆盖及反向编辑后 `persistent` 恰好一项，原本没有时不补，Chat 不新增。没有向真实供应商发送请求。 |
| U2 | [定价回归](../../crates/cc-switch-core/src/database/usage.rs)覆盖限定别名、相似但不匹配的 ID、精确价优先及两次回填金额相同。未核验外部报价。 |
| T1 | [托盘](../../src-tauri/src/tray.rs)对 Claude 下的 Codex OAuth 卡优先使用绑定账号，其次默认账号，无账号或禁用时不借用 Claude 额度。测试覆盖新旧账号结果逆序到达；未对照真实托盘和账号卡片。 |

### 终端与并发

- **K1**：[真实 CLI 进程测试](../../crates/cc-switch-cli/tests/rescue.rs)在无数据库时验证白名单、分页、同 ID 多来源、来源被替换、残缺末行、4096 字符截断及只打印恢复命令。分页限制输出量，不代表扫描文件数减少。
- **K2**：显式同步按应用选择，桌面常规扫描、Codex 重建与 CLI 共用文件锁。两个 CLI 进程合计导入 1 条，复跑跳过；模拟桌面重建的核心临界区导入 2 条后，并发 CLI 导入 0 条，账本共 2 条。另用损坏的压缩文件验证全部失败退出 1、一好一坏部分成功退出 2。未启动真实 GUI 进程并发操作。
- **K2 日界线**：在本地 2026-12-15、12-09、11-16 各自零点及前一秒各放 1 条会话记录。显式同步 6 条后，`today`、`7d`、`30d` 总量分别为 1、3、5，模型和供应商分组合计一致，三次只读查询前后数据库文件哈希不变。
- **K3**：TUI 首页和路由页与 `proxy show` 共用进程内快照。同一隔离库、后台未运行时，新旧命令的监听地址、应用、进程状态、记录和日志开关一致；新版另列监听就绪和客户端接入，查询前后数据库文件哈希不变。首次联网使用持久化出站代理的进程测试通过。

### TUI 首屏实测

Windows GNU 调试版，ConPTY 150 × 50，同一隔离数据库、同一批 20 个合成会话。先基线后合入版，各连续启动 4 次，均正常退出。首帧以「工作区」出现计，首页状态以「代理配置」出现计；时间从进程启动起算，单位毫秒。

| 版本 | 首次首帧 / 首页状态 | 后三次首帧 | 后三次首页状态 |
| --- | --- | --- | --- |
| 合入前 | 246 / 1770 | 204、207、188 | 1726、1730、1721 |
| 合入后 | 185 / 1605 | 158、192、174 | 1564、1590、1570 |

热启动首帧中位数 **204 → 174 ms**，首页状态中位数 **1726 → 1570 ms**。40 ms 间隔采样观察到基线的 CLI 子进程，新版未观察到。采样可能漏掉短进程，未精确计数；未清空操作系统缓存，首次数据不能视作严格冷启动。

### 回归范围

| 项目 | 结果 |
| --- | --- |
| 前端 `pnpm test:unit` | 305 个文件，3113 通过，0 失败，662.06 秒。全量后仅加强 F2 的网关断言，单独复跑该文件 6/6。 |
| 核心库 `--lib` | 3955 通过，9 忽略，0 失败，执行 254.44 秒。 |
| 桌面库 `--lib` | 601 通过，1 忽略（真实钥匙串），0 失败，执行 31.07 秒。 |
| CLI `cargo test` | 49 个单测、14 个进程集成测试，共 63 通过，0 忽略、0 失败。 |
| 其他检查 | `pnpm typecheck`、`pnpm check:layers`（6 项规则测试，8 条已登记依赖边）、`pnpm build:renderer` 通过。构建首次因系统临时目录拒绝访问失败，改用仓库 `target` 下的独立临时目录后通过。 |

Rust 使用 Windows GNU、离线、单测试线程、各自独立的 `CC_SWITCH_TEST_HOME`，桌面和 CLI 使用 `--locked`。未做 Linux 实机、真实桌面交互和安装包构建。
