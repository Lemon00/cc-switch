# DeepSeek Harness 接入

DeepSeek Harness 的应用 ID 为 `dsh`，命令为 `dsh`，npm 包为 `@deepseek-ai/dsh`。原生供应商可以共存；从 CC Switch 1.0.2 起，也可使用本地路由、模型聚合与故障转移。

## 本地路由与模型聚合

在供应商页选择路由或聚合模式后，CC Switch 向目标 profile 写入 `cc-switch-router` 节点。路由模式保留直连供应商，发布当前路由供应商的模型；聚合模式先将原生供应商读回 CC Switch，再从 profile 移除直连供应商节点，只发布已加入成员的模型池。公共模型合并为 `group/模型名`，独有模型保留账号前缀。默认模型仍由 DeepSeek Harness 原生界面管理；要使用本地代理，需在原生客户端选择 CC Switch 下的模型。

聚合期间添加、编辑或删除账号会更新 CC Switch 保存的配置，刷新列表和初始化 profile 不会重新写入直连节点。退出聚合或关闭 CC Switch 时，按最新保存的配置恢复已添加的直连供应商，并保留进入聚合时各 profile 的账号范围；新增账号和新初始化的 profile 沿用统一添加行为。未添加的档案和已移除、已删除的账号不会被恢复。DeepSeek 官方登录由独立的原生插件管理，登录状态保持不变。

进入聚合前和聚合期间刷新列表时，都会检查各 profile 的同名供应商配置是否一致、原生条目能否完整恢复；不兼容时会提示对应账号和文件，并保留已保存的恢复配置。未在 CC Switch 显式修改的 API Key 继续使用原生凭据引用，退出时不会覆盖原生文件中已轮换或已删除的凭据。

路由凭据、profile 文件、模式状态，以及设备本地的 `$DSH_HOME/.cc-switch-aggregation-restore.json` 恢复信息使用同一操作记录；恢复信息只记录 profile 归属、凭据引用和指纹，不保存明文 Key，恢复直连后移除。部分写入或状态提交失败后，下次操作或启动会尝试补完；已经被外部修改的文件保留外部内容。退出路由时移除受管路由节点。正在使用的路由供应商不能删除，即使其保存的配置已损坏。操作方法见[聚合模式指南](guides/aggregation-mode-guide-zh.md)和[故障转移](user-manual/zh/4-proxy/4.3-failover.md)。

## 安装、升级与卸载

在「应用」页找到 **DeepSeek Harness**，可以检查版本、安装、升级、诊断多处安装、预览并卸载指定位置的安装。

- 安装：`npm i -g @deepseek-ai/dsh@latest --engine-strict`。
- 升级：沿用现有工具管理机制，优先定位实际安装位置及包管理器；npm 升级保留 `--engine-strict`。
- npm 手动卸载：`npm uninstall -g @deepseek-ai/dsh`。自动卸载核对包名和实际 npm prefix，只移除所选安装。
- 配置、凭据、Skills 和会话数据保留。无法确认归属的安装沿用现有手动处理流程。

安装和升级保留 npm 的 `--engine-strict`，由 npm 校验发布包及依赖的运行时要求并报告兼容性错误。

安装后在终端运行 `dsh web` 打开官方 Web 界面。

## 供应商与模型

在侧栏选择 DeepSeek Harness，添加供应商时可以选择已有的厂商、第三方平台、云服务商、本地服务预设，也可手动配置。预设复用已维护的 Pi 厂商信息，并转成 DeepSeek Harness 的原生协议、模型、请求头和兼容参数；仅提供原生适配器支持的三种协议：

- OpenAI Chat Completions：`openai-completions`。
- OpenAI Responses：`openai-responses`。
- Anthropic Messages：`anthropic-messages`。

添加的供应商写入 `web`、`desktop`，以及已初始化的 `headless`、`acp` profile 的 `llm-pi-ai.config.providers`。Web 或 Desktop 缺少 `cordis.patch.yml` 时会提前创建；客户端首次启动时保留已有补丁并补齐其他文件（[上游 `initProfile` 实现](https://github.com/deepseek-ai/deepseek-harness/blob/f3803c96974ad4a94195fb97e5c637e9c2a3afe3/packages/boot/app-boot/src/profile.ts#L223-L249)）。`sdk`、`sdk-minimal` 供嵌入开发使用，不写。添加、编辑、移除对所有目标 profile 一起做。多个供应商可以同时添加；「移除」只从原生配置移除，保留 CC Switch 中可再次添加的档案；删除档案同时移除其原生节点。供应商 key 不覆盖同名节点。已有配置在列表刷新时导入，原生节点被其他程序移除后，档案变为未添加。

列表和「已添加」状态读取**所有**已初始化 profile，`web`、`desktop` 优先：只在某个 profile 里存在的供应商（例如在 DeepSeek Harness 的 headless 界面里原生添加的）也会显示出来，不会出现「列表里没有、添加时却说 key 已占用」的死角。每个 profile 里的同名节点内容必须与优先显示的那份一致：如果用户在 DeepSeek Harness 原生界面里改了其中一份（换端点、换模型、换凭据引用），CC Switch 编辑或移除时会拒绝写入并指出是哪个 profile 不一致，而不是用优先显示的那份静默覆盖。MCP 条目比较实际存在的副本：优先显示的 profile 缺少某条 MCP 时，使用其他 profile 中已有的条目作为比较基准；缺少副本不会阻止编辑或删除，内容确实不同才报错。

启动 CC Switch 或打开 DeepSeek Harness 供应商页时，会检查首次遇到的目标 profile。尚无受管供应商的 profile 会补入 `liveConfigManaged` 为真的供应商，尚无受管 MCP 的 profile 会补入已为 DSH 启用的服务器；现有原生配置保留。完成记录保存在 `$DSH_HOME/.cc-switch-profile-sync.json`，和本次配置写入一起提交、失败一起回滚。以后用户在原生客户端删除条目，即使删空，也不会因重启或刷新页面反复补回。

供应商的模型出现在 DeepSeek Harness 的模型选择器中。默认模型和 `sdk` 类 profile 通过 DeepSeek Harness 原生界面管理。CC Switch 的「添加」不会更改原生默认模型。

`$DSH_HOME/cordis.patch.yml`（home 级补丁）在所有 profile 之后生效。如果其中有 `llm-pi-ai` 的 `config`，写进任何 profile 的供应商都会被盖住，此时添加、编辑直接报错「供应商被 home 级补丁覆盖，请先在该文件里移除」。仍可移除 profile 中的条目或删除 CC Switch 档案。

API Key 写入原生 `.credentials.yaml` 的 `refs`，profile 仅保存 `apiKeyEnv` 引用。只有登录 `records`、尚未建立 `refs` 或 `refs` 为 null 的原生凭据文件也可读取，首次写入 Key 时再创建 `refs` 并保留登录记录。编辑已有供应商且 Key 不变时保留其原生引用；改用新 Key 时使用 CC Switch 为该供应商生成的独立引用。移除供应商保留凭据，避免影响可能复用同一引用的配置。CC Switch 的供应商档案仍沿用项目现有的本机保存和同步机制。

## 数据位置

| 能力                   | 原生位置与行为                                                                                             |
| ---------------------- | ---------------------------------------------------------------------------------------------------------- |
| 数据目录               | `$DSH_HOME`，未设置时为 `~/.dsh`                                                                           |
| 供应商、模型           | `profiles/{web,desktop}/cordis.patch.yml`，以及已有的 `headless`、`acp` 补丁中的 `llm-pi-ai` 插件 override |
| API Key                | `.credentials.yaml` 的 `refs`；保留其他 refs 与 records                                                    |
| MCP                    | 同一组 profile 的 `insert` 列表中每个服务器一个 `@deepseek-ai/dsh-mcp-client` 插件条目                     |
| DeepSeek 账号（OAuth） | `.credentials.yaml` 的 `records["deepseek-account-platform/default"]`，Web 与 Desktop 共用                 |
| Skills                 | `skills/<目录>/SKILL.md`                                                                                   |
| 全局提示词             | `AGENTS.md`                                                                                                |
| 会话                   | `sessions/<项目>/<会话>/session.vN.jsonl` 或 `.jsonl.zstd`                                                 |

`DSH_HOME` 需要由 CC Switch 进程继承。Web/CLI、Desktop 共用 `$DSH_HOME` 下的凭据、会话、Skills 和 `AGENTS.md`，只有 profile 各自独立。

## DeepSeek Harness Desktop

Desktop 不单独作为一个应用：它和 Web 共用凭据、会话、Skills 和 `AGENTS.md`，供应商和 MCP 也总是同时写进 `web` 和 `desktop` 两个 profile，所以侧栏和「应用」页只有一个 DeepSeek Harness，它的供应商、MCP、Skills、提示词同时作用于 Web 和 Desktop。

## DeepSeek 账号（OAuth）

授权中心有 DeepSeek Harness 一组：可以用浏览器登录 DeepSeek 账号，流程与 DeepSeek Harness Web 相同（PKCE S256，`auth-api/v0/dsh/auth_init`、`auth_exchange`，本机 `127.0.0.1` 回调，取消时 `auth_cancel`），登录写进 Web 与 Desktop 共用的 `.credentials.yaml`，运行中的 DeepSeek Harness 会自动重新读取。也可以在 DeepSeek Harness 里登录，CC Switch 读取同一份记录，显示账号、充值余额和赠金余额，退出登录时两端同时退出（先删本地记录，再尽力通知平台）。查询账号和远程退出前都会核对凭据的 `issuer`；账号令牌只发往 `https://platform.deepseek.com`，请求不跟随重定向。其他 issuer 的凭据仍可在本地退出，不会向它发送请求。

## 会话与用量

Web 和 Desktop 共用 `$DSH_HOME/sessions`，会话里没有记录是哪一端创建的，因此会话页和用量页把两者合并为一个 DeepSeek Harness 来源。用量导入器（沿用 [PR #8771](https://github.com/farion1231/cc-switch/pull/8771)）读取 `assistant/message` 的 token 用量；走 DeepSeek 账号路由（`source.provider` 为 `deepseek-account`）的请求单独记为「DeepSeek 账号（OAuth）」，其余记为会话日志。

用量导入按字节游标增量读取：游标记下已处理到的文件位置，每次同步只读追加的那一段、只解压新增的 zstd 帧，不再整份重读重解压（长会话每次同步的代价与新增量成正比，而不是与会话总长度成正比）。未完成请求的 `step/start` 时间与游标一起保存到数据库，`assistant/message` 即使落在下轮同步或应用重启后，也能计算耗时和首字时间；旧版游标会重读一次以恢复上下文，并沿用去重账本。末尾写了一半的帧不会被跨过，游标停在最后一个完整帧，等下一轮补全；日志被重写或变短时从头重扫，去重账本保证不会重复入库。

MCP 支持 stdio 和 Streamable HTTP，SSE 会提示改用 HTTP。新增使用 DSH 的 `insert` 补丁创建插件，读取、修改和移除支持同一插入列表中的多个插件；移除最后一个补丁时写回 `[]` 并保留文件头注释。修改保留原生超时、重连等扩展字段；更换传输类型时移除旧的启动或连接参数。发生数据库保存失败时恢复原生文件。

Skills 复用现有应用同步、导入、更新和迁移机制，并启用副本归属保护：不会在普通重新同步或卸载未启用的技能时删除用户自行安装的同名目录。

会话页支持阅读正文、思考、工具调用、工具结果及模型与 token 元数据。阅读器保留原始对话和完整工具输出，跳过只修改模型历史的 `surfaceOp: { op: 'replace', ... }` 替换副本，因此自动压缩摘要和工具输出裁剪不会覆盖用户看到的记录。压缩日志按完整的独立 zstd 帧读取，尚未写完的最后一帧或 JSONL 行留待下次刷新；同一会话目录只选择最高版本的日志。恢复和删除在 DeepSeek Harness 原生界面完成。

## 配置保留与支持边界

普通供应商和 MCP 写入使用原子替换，并遵循 DeepSeek Harness 的 `<文件>.lock` 独占文件锁与 PID 记录；文件写入与数据库提交之间失败时恢复写入前的内容。本地路由切换则使用前述恢复记录，在开始发布后补完文件和模式状态。

修改保留其他顶层补丁的原始文本（含注释与 `!!js`），并保留目标插件中的其他供应商、配置项及未编辑的扩展字段。被修改的顶层补丁（含其 `insert` 列表）及凭据文档会重新序列化，其中的 YAML 注释和排版不保证保留。无法解析的 YAML、重复插件 ID、无法安全定位的 MCP 条目会报错并保留原文件。供应商本身含动态 YAML 时请在原生配置中编辑。

普通供应商写入在一次修改中同时提交所有目标 profile 与凭据文件：每个文件各自持有 DSH 原生的 `<文件>.lock`，先算出全部新内容再写盘，任一文件或数据库提交失败时全部还原。改写后的 profile 写盘前重新解析一次，删除条目会让别处的别名失去锚点时拒绝写入。

残留的 `<文件>.lock`（上一个写入进程崩溃留下）不会被当成永久占用：锁里记录的 PID 已经不存在的直接接管，两个平台再用修改时间兜底；写入方还活着时仍然按冲突处理，不会两个进程同时改一个文件。

若某个 profile 目录是指向另一个 profile 的链接（符号链接、Windows junction，或大小写、8.3 短名等路径别名），两者指向同一个 `cordis.patch.yml`。CC Switch 按文件的真实位置识别目标，同一个文件只加一把锁、只写一次，不会因为同一份文件被列出两遍而报并发冲突；没有别名时各 profile 仍各自独立写入。完成记录 `$DSH_HOME/.cc-switch-profile-sync.json` 按实体文件记名，别名期间只记录被指向的那个 profile 名。

`headless` profile 的默认组合关闭了 `credentials` 插件。向该 profile 写入使用已存储凭据的供应商或路由节点时，如果补丁中尚无 `credentials` 条目，CC Switch 会补充启用配置；已有条目保留用户设置。若用户明确禁用了插件，仍需自行启用或导出对应的 `CC_SWITCH_DSH_<供应商>` 环境变量。

## 实现与回归入口

原生配置位于 `crates/cc-switch-core/src/dsh_config.rs`，MCP 适配在 `mcp/dsh.rs`，会话用量导入在 `services/session_usage_dsh.rs`。桌面账号逻辑在 `src-tauri/src/services/dsh_account.rs`。

先按[测试指南](testing.md)设置隔离目录，再按修改范围选择：

```bash
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --lib dsh -- --test-threads=1
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --test dsh_aggregation_restore -- --test-threads=1
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib dsh -- --test-threads=1
cargo test --locked --manifest-path src-tauri/Cargo.toml --test dsh_commands -- --test-threads=1
```

回归关注出厂 profile 首次写入、多 profile 冲突、凭据保留、MCP 写入失败补偿，以及 JSONL / zstd 会话增量导入和重复计量。集成测试见 [dsh_commands.rs](../src-tauri/tests/dsh_commands.rs)；这些命令不是当前工作树已经通过全量测试的声明。

原生 DSH 版本变化时，需要另外核对其配置补丁、模型字段及真实会话格式。历史机器上的耗时和通过数量不作为当前验收结果。

## 原生格式依据

2026-10-24 核对官方源码 `22ddee3792402c3e70ec5f86a63c3e3e895a2f60`：

- [模型配置](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/docs/user/guide/providers.md)。
- [pi-ai 适配器](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/llm/llm-pi-ai/README.md)。
- [MCP](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/mcp/mcp-client/README.md)。
- [Skills](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/skill/skill-filesystem/README.md)。
- [全局指令](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/context/agent-instructions/README.md)。
- [会话阅读与模型历史的区别](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/core/session/src/surface.ts#L78-L93)。
- [凭据存储](https://github.com/deepseek-ai/deepseek-harness/blob/22ddee3792402c3e70ec5f86a63c3e3e895a2f60/packages/credentials/credentials-local/README.md)。
