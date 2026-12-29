# Antigravity CLI（agy）接入 CC Switch

## 范围与现状

`agy` 是独立应用 ID，复用 CCS 的供应商、Skills、MCP、会话和用量页面。它与 Gemini CLI 的数据库标记、供应商选择和文件路径分别管理。此次在已有未完成实现上直接补齐；不迁移或覆盖 Gemini CLI 的配置。

| 功能       | 实现                                                          | 数据来源 / 写入目标                                             |
| ---------- | ------------------------------------------------------------- | --------------------------------------------------------------- |
| 供应商切换 | 官方登录、第三方网关直连、本地路由和聚合                      | `~/.gemini/config/config.json`、卡片终端的私有目录              |
| 模型选择   | 官方卡读取本机 `agy models`，网关卡按协议取模型或手动填写     | `config.model.name`、`gateway.models` 和 `gateway.modelOptions` |
| Token 信息 | 输入、输出、缓存读写；会话消息元数据和统一用量面板            | `brain/<id>/.system_generated/logs/transcript_full.jsonl`       |
| MCP        | 导入、编辑、独立启用/禁用、删除、重新同步                     | `~/.gemini/config/mcp_config.json`                              |
| Skills     | 扫描导入、安装、启用/禁用、更新、迁移存储、卸载               | `~/.gemini/config/skills/<name>/`                               |
| 会话       | 列表、摘要、工作目录、消息预览、Token、恢复命令、CLI 会话删除 | 只读 SQLite 索引和 JSONL 日志（CLI / IDE / ACP / T3 Code）      |

本机 CLI 自带文档明确全局定制目录为 `~/.gemini/config/`。公开迁移文档存在不同历史路径，因此本次以安装版本的内置文档和隔离 HOME 实测为准。参考：[官方 MCP 说明](https://www.agy.dev/docs/cli/mcp)、[官方迁移说明](https://www.antigravity.google/docs/cli/gcli-migration/)。MCP 与 Skills 的全局目录可能被同机其他 Antigravity 产品共享，CCS 页面显示实际写入路径。

## 供应商、凭据和模型

官方卡使用模型显示名。点击「获取模型列表」时，CC Switch 运行本机 `agy models`。编辑账号绑定不会切换当前登录。如果本机已启用第三方网关，命令可能列出该网关的模型。此时可手动填写目标账号的模型显示名。

第三方卡使用模型 ID。下面是保存在 CC Switch 中的网关配置示例，密钥为占位符。

```json
{
  "env": {
    "GEMINI_API_KEY": "your-key",
    "GOOGLE_GEMINI_BASE_URL": "https://relay.example"
  },
  "gateway": {
    "wireProtocol": "genai",
    "customHeaders": { "X-Team": "example" },
    "models": ["gemini-example"],
    "defaultModel": "gemini-example"
  }
}
```

- Gemini 原生协议（`genai`）默认取 `/v1beta/models?pageSize=1000`，地址留空时使用 Google 的 Gemini API。Google 官方地址只发送 `x-goog-api-key`，第三方 GenAI 网关同时携带 Bearer 和 Google Key。
- OpenAI 兼容协议（`openai`）要求填写 API 端点，默认取 `/v1/models`，使用 Bearer 鉴权。版本号已在路径末尾时，常规数字版本地址会优先取该版本下的 `/models`。
- 获取列表和代理转发都带上有效的自定义请求头（包括 `User-Agent`），忽略空值、未命名的草稿和受保护的请求头。直连的自定义头会保留在卡片中。代理使用卡片的 API Key 生成 Bearer，不接受自定义 Authorization 覆盖。GenAI 允许单独指定 `x-goog-api-key`。请求不会跟随重定向。修改有效请求头、地址、密钥或协议会清空候选列表和未应用的勾选，保留已经配置的模型。保存时首个非空 ID 是默认模型。
- 请求头名称不区分大小写。重复且值相同的头会合并，值冲突或格式非法时须先修正。只改名称大小写不会清空勾选。
- 原生直连会自行追加标准版本。代理遇到 `/v4` 这样的数字版本时优先复用该版本。单路由查询收到 404 或 405 后会试标准子目录。成功后，同一代理进程会按供应商、地址、协议和凭据等连接设置记住路径，调整排序不影响结果。若网关要求 `/v4/v1` 或 `/v4/v1beta`，建议直接填写完整端点，尤其是静态模型、聚合成员等不会查询上游目录的场景。代理不会为探测地址重放生成请求。
- 代理跳过以 `ccs-`、`models/` 开头或以保留推理档位标记结尾的原始 ID，避免 agy 去掉前缀后误选其他成员。Gemini 资源名 `models/foo` 中的标准前缀会先解析掉，模型 ID 为 `foo`。若手动配置的 ID 全部冲突，请换用其他模型或直连。接管、恢复和编辑当前路由都会检查。直连保留原始 ID。
- 两种网关协议都接受 `models` 中只有 `name` 的模型，例如 `plain-gpt`。有 `slug` 或 `id` 时优先使用它们。目录同时包含 `data` 和 `models` 且有共同 ID 时，按 `data` 的范围和顺序发布，按 ID 补充能力和参数。两份名单完全不重合时，优先使用 `models` 中明确带 `models/` 前缀的资源名，避免把附带的展示名当成模型。
- 编辑器按 `nextPageToken` 翻页并去重。代理会跳过过滤后为空的中间页，非空页由 agy 继续翻页。单次自动读取最多 32 页，游标重复时停止。GenAI 聚合回退到 `/v1/models` 时保留 `pageSize` 和 `pageToken`。
- 动态聚合只在末页追加一次成员。一次目录请求的上游探测、自动翻页和正文读取共用 10 秒。默认上游超时或拒绝时仍会返回成员。如果没有指定模型，agy 可能选中首个可用成员，生成请求和费用会归到该成员。目录查询只记录尝试明细，不计入生成请求。
- 发布时输出最多为上下文的一半。agy 1.6.4 在部分窗口下会在发送前失败，窗口大于 40000、小于 54000 时按 40000 发布。动态目录中只给上下文且小于 80000 时，代理补充窗口的八分之一作为输出上限，最多 4096。卡片原值保留。很小的窗口可能仍不足以容纳原生客户端的提示和工具定义，请按上游实际能力配置。
- 收到 HTTP 403 时，先检查 API 地址、账号权限和供应商允许使用的客户端。能获取列表不代表拥有每个模型的调用权限。

### 网关配置写入位置

- **直连**将网关、模型选项及可选的 CA 路径写到 `~/.gemini/config/config.json`。文件可能包含真实密钥和自定义凭据头，分享配置前请脱敏。启用官方登录卡时移除 CC Switch 管理的网关配置。切到不带 CA 的配置时，即使旧卡的请求头已无法通过校验，也会清理与旧卡一致的 CA 路径，保留用户自行修改的值。
- **路由和聚合**将网关指向本地代理，使用占位密钥。代理转发时加上游凭据和请求头。配置自定义 CA 的卡只能直连。GenAI 模型表由代理返回。OpenAI 默认供应商已配置模型时，成员模型追加到原生模型表。未配置模型时，代理在 `/v1/models` 合并默认供应商和成员的模型。上游列表不可用时仍返回成员模型。
- **从第三方卡打开终端**使用 `--gemini_dir` 指向卡片的私有目录，网关写在该目录的 `config/config.json`。启动时清理可能覆盖网关的环境变量。已运行的进程不会热切换。

导入时先读取已启用且能还原密钥的网关，再回退到 `~/.gemini/antigravity-cli/settings.json` 里的模型显示名。旧版 `env.GEMINI_MODEL` 仍可读取。

## 数据持久化和兼容性

`mcp_servers` 和 `skills` 各自用 `enabled_agy` 保存 Antigravity 开关；新建与升级路径由数据库 schema 和迁移测试覆盖。旧的导入 JSON 没有 `agy` 字段时默认关闭。

MCP 支持 stdio 和 Streamable HTTP，兼容导入旧 `serverUrl`，拒绝 agy 不支持的 SSE。禁用写 `disabled: true`，保留本地选项；删除仍启用于 agy 的服务器会移除对应原生条目。数据库的关闭标记不记录托管历史，因此删除未启用于 agy 的服务器时保留原生配置，即使同名禁用条目的传输字段完全相同；如需删除保留的禁用条目，应在 agy 中操作。切换传输方式时清理旧传输字段，保留非传输选项和未托管服务器。数据库提交失败会恢复原文件；重新同步不会因为数据库中的默认关闭标记而删掉未托管条目。

Skills 复用既有 SSOT、下载、链接/复制和备份机制，新增独立持久开关。对同名原生目录先核对内容和归属；外部修改不静默覆盖。更新使用暂存副本，数据库失败时恢复旧文件；显式切换也支持回滚。迁移存储时重定向托管链接，卸载前验证选中的原生副本，保留未启用的外部同名目录。

## 会话和 Token 语义

会话同时扫描以下 `brain` 目录（各自带同级 `conversation_summaries.db`）：

- Antigravity CLI：`~/.gemini/antigravity-cli/brain`
- Antigravity IDE：`~/.gemini/antigravity/brain`
- 独立 ACP：`~/.gemini/antigravity-acp/brain`
- 第三方 Key 私有目录：`~/.cc-switch/agy/<供应商 ID>/antigravity-cli/brain`
- T3 Code 隔离实例：`~/.t3/userdata/providers/antigravity/<instance>/antigravity-acp/brain` 及 `dev` 对应目录（支持 `$T3CODE_HOME`）

缺失的目录会被忽略，同一会话 ID 只计一次。

会话列表以只读方式打开 SQLite，读取 `conversation_summaries` 的标题、预览、工作目录和时间。列表优先使用索引，避免每次刷新都解析所有正文；没有索引时回退解析 JSONL。只有二进制记录、没有可读日志的会话仍可展示摘要和恢复命令，不伪造正文。

JSONL 按 `step_index` 排序，同步骤重复写入取最后一条，容忍尾部未写完的数据。支持解析结构化工具/对话步骤，并过滤内部（如 `/btw` 旁白）或空会话。路径归属经过校验，目录中的链接不能将会话读取引向根目录外。

恢复命令：默认 CLI/IDE 会话为 `agy --conversation=<id>`，第三方 Key 私有目录会话为 `agy --gemini_dir=<私有目录> --conversation=<id>`，ACP / T3 Code 会话不提供命令行恢复。**删除权限**：CLI 会话（`antigravity-cli/brain`，含默认 CLI 与私钥目录）支持在 CC Switch 中删除，删除时会一并清理对话目录与 `conversation_summaries.db` 摘要索引；IDE（`antigravity/brain`）与 ACP（`antigravity-acp/brain`）会话仍需在原应用中删除。

此外，在 macOS 上「授权中心」提供 Antigravity 账号管理，通过系统钥匙串保存和切换 `agy` 的官方登录账号。

Token 用量只导入完成的模型响应。实测使用本地模拟 Gemini SSE 响应：输入总量 100、缓存 20、回答 5、思考 7，agy 导出的结果为：

- `input_tokens = 80`：已经排除缓存，数据库明确标为 fresh input。
- `cache_read_tokens = 20`：单列展示，不从 80 再扣一次。
- `output_tokens = 12`：已经包含思考，不再额外累加 7。

该合成样例保存在 `tests/fixtures/sessions/agy.jsonl`，不含真实对话或凭据。用量按会话 ID＋步骤 ID 去重，去重账本与明细一起事务提交；旧明细被保留策略清理后也不会重复导入。已完成步骤被改写时只更新仍然保留的明细。

用量模型优先取 JSONL 响应中的模型字段或该步骤之前的 `Model Selection` 事件。两者均缺失时（例如子代理会话），从同一 CLI、IDE 或私有目录下的 `conversations/<id>.db` 只读查询：通过 `steps.metadata` 的生成记录编号，读取对应 `gen_metadata` 中的模型名称：优先取带档位的完整 ID（如 `gemini-4-argon-high`，与 `Model Selection` 得到的 ID 一致，计价时剥掉档位；旧版若记的是显示名也按同样规则转换），没有时回退到基础模型名（如 `gemini-3.8-flash-n`）。Protobuf 仅解析关联和模型字段，不通过对话正文或 `flash`、`pro` 档位猜测模型。数据库忙或不可读时继续导入 Token，保留已经恢复的模型名称；后续同步可补全仍保留的 `unknown` 明细。

无法确定的模型仍记为 `unknown`。费用沿用现有模型价格表估算，不代表实际账单；查不到价格时为 0；Gemini Flash 的原生 `-tiered` 接口名（如 `gemini-3.8-flash-tiered`、`gemini-3.7-flash-tiered`）在没有独立自定义价格时精确回退到同名基础 `gemini-<版本>-flash` 价格估算（不会前缀匹配到 `-flash-lite` 等子型号），`-n` 等其他原生后缀仍沿用原有价格匹配规则。用量导入不从当前供应商反推历史模型，也不更改原生登录、订阅额度或计费。

## 实现与回归入口

配置及终端投影位于 `crates/cc-switch-core/src/agy_config.rs` 与供应商服务；MCP 适配位于 `crates/cc-switch-core/src/mcp/agy.rs`。账号桌面适配在 `src-tauri/src/services/agy_account/`。回归覆盖配置保留、禁用与删除、失败补偿、会话解析及账号取消行为。

先按[测试指南](testing.md)设置隔离目录，然后按需运行：

```bash
cargo test --manifest-path crates/cc-switch-core/Cargo.toml --lib agy -- --test-threads=1
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib agy -- --test-threads=1
```

真实 agy / API 联调不属于普通单元测试。`src-tauri/src/agy_smoke_tests.rs` 中的原生联网测试默认忽略，需要单独配置临时凭据和隔离目录；普通测试通过不能替代真实登录、模型可用性或工具权限验证。

无界面模式下应同时检查响应内容和权限拒绝信息，而不只看进程退出码。模型 ID 应以对应接口及原生工具返回值为准，不要通过全局替换连字符猜测模型名称。

## 深链接导入

统一入口是 `ccswitch://v1/import`，agy 使用独立的 `app=agy` / `apps=agy`：

- **供应商**使用 `resource=provider&app=agy`，需要密钥和端点。`apiFormat=gemini_native` 对应 Gemini 原生协议，`apiFormat=openai_chat` 对应 OpenAI 兼容协议。确认导入并指定 `enabled=true` 时会尝试切换到该供应商。只想保存卡片时使用 `enabled=false`。
- **内联配置**使用 Base64 编码的 JSON。可在 `env` 内或顶层填写 `GEMINI_API_KEY`、`GOOGLE_GEMINI_BASE_URL`（兼容 `GEMINI_BASE_URL`）和 `GEMINI_MODEL`。`gateway.models`、`gateway.defaultModel` 和支持的 `gateway.modelOptions` 会导入。URL 的 `model` 优先，其次使用网关默认或首个有效 ID。没有网关模型时再读取 `config.model.name` 和 `GEMINI_MODEL`。协议由 `apiFormat` 指定，其他环境变量和自定义头不随链接导入。预览中的密钥会打码，远程 `configUrl` 仍不支持。
- **MCP**：`resource=mcp&apps=agy`；`apps=agy,codex` 可同时指定多个应用。`config` 为 Base64 编码的 `{"mcpServers":{...}}`。同 ID 已存在时保留数据库中的服务器定义，仅合并应用开关，再走统一 MCP 同步；agy 不支持的 SSE 会报告导入失败。
- **Prompt**：`resource=prompt&app=agy`，`content` 为 Base64 Markdown，确认后保存到 agy 提示词列表；启用时使用既有 Prompt 路径解析和写入逻辑。
- **Skills**：`resource=skill&repo=owner/name&branch=main` 只添加所有应用共享的技能仓库，不下载或安装技能，也不会因附带 `app=agy` 自动启用。随后在 Skills 页面选择技能并为 agy 启用。

供应商示例（所有凭据都是占位值；链接参数需 URL 编码）：

```text
ccswitch://v1/import?resource=provider&app=agy&name=Antigravity&endpoint=https%3A%2F%2Fgenerativelanguage.googleapis.com&apiKey=YOUR_KEY&model=YOUR_MODEL&apiFormat=gemini_native&enabled=false
```

深链接供应商沿用现有 API Key 导入规则，需要密钥和端点；不通过链接导入或接管 OAuth 登录。会话预览、Token 统计和会话恢复不是导入资源，没有新增对应 `resource` 类型。

### 原生登录与网关的区别

官方登录卡不需要 API Key。查询使用当前本机配置，手动写入草稿的密钥和地址不会用于官方查询或启用。保存登录模型时使用 `agy models` 第二列的显示名（如 `Gemini 3.8 Flash (Low)`）。第一列别名可传给 `--model`，写入原生登录设置可能回退到默认模型。

网关卡使用 API 返回的 ID。Gemini 原生协议可只填 Key，OpenAI 兼容协议需要同时填写 Key 和端点。旧版通过环境变量启动的 Key 模式依赖内置 Gemini 模型清单，这项限制不适用于网关的模型表。
