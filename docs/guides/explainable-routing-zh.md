# 聚合策略、请求决策与模型能力

公共模型池为 Claude、Codex、OpenCode、DeepSeek Harness 提供优先级和可选会话绑定，默认按上游失败推进账号。OpenCode 代理接入仅支持原生 V2 provider 配置。独有模型及旧的固定账号模型 ID 保持固定账号语义。

## 配置聚合策略

桌面进入当前应用的聚合设置，选择轮询或优先级，并按需开启会话绑定。优先级列表使用供应商 ID；实际请求只从提供所选同一上游模型的聚合成员中选取，未列出的成员排在末尾。修改在后续请求生效，不改变默认账号。

- **轮询**：每个应用、每个公共模型独立维护当前账号。成功请求保持当前账号，上游可重试错误推进到下一账号；熔断或不允许参与的账号被排除。
- **优先级**：按保存的账号顺序选择，失败后在同一模型池继续尝试。
- **会话绑定**：客户端提供稳定会话标识时优先使用绑定账号；缺少标识时退回请求级策略，请求详情说明原因。绑定按应用和模型池隔离，仅存在于当前代理进程，空闲 30 分钟过期，最多保留 4096 项；重启会清空。

账号、凭据、模型配置、策略或恢复代次变化会使旧绑定失效。401/403 清除失效账号绑定，本次重试成功后可绑定新账号。较早请求的迟到结果不能覆盖更新的绑定。绑定仅用于选择账号，不承诺加密思考、工具状态或其他后端专属会话内容可以跨账号恢复。Codex 官方账号不进入 API Key 重试链。

重试上限、超时、熔断与半开探测沿用现有执行层。已开始输出的流不会透明重放整个请求。发送后取消可能留下“上游执行结果未知”的记录。

## 查看请求决策

开启请求记录后，在用量与日志的请求详情中查看策略、绑定命中或失效、候选顺序、排除原因、最后尝试账号和停止原因。切到 attempts 可查看每次尝试的状态；这些记录不增加计费用量。决策不保存请求正文、原始会话标识或凭据。关闭记录时策略仍生效，但不保存诊断详情。

## 模型能力档案

供应商卡片菜单打开“模型能力档案”。档案按应用、供应商和已保存模型展示别名、协议、上下文、输入类型、推理/工具字段及价格来源。API 供应商使用上游模型 ID；Antigravity 只能展示其保存的客户端模型显示名，不能据此证明上游身份。相同名字在不同账号上的配置各自独立。

证据分为已保存配置、实际生成目录和 `models.dev/<供应商>` 声明。旧配置未记录字段最初来自手填还是导入时，统一显示为“已保存配置”。目录声明不等于已验证；缺少证据的能力保持未知。Codex 第三方目录复用生产目录生成规则，官方账号不合成第三方目录。

网络不可用时，目录查看可使用过期的本地缓存，并保留原缓存时间。价格同步只接受一小时内的缓存或成功下载的新目录；下载失败且缓存过期时保留现有价格和上次成功时间，记录同步错误，允许下一次自动同步继续重试。

“刷新远端目录”更新本地目录缓存，不写供应商配置。网络失败保留最后有效缓存；缓存超过 7 天显示过期。“应用缺失字段”仅填充当前预览中仍有效且来源一致的缺失上下文、输出上限或输入类型，保留已有值，跳过冲突。Codex 只应用其支持的上下文和文字/图片输入字段。预览后账号或目录发生变化时必须刷新。

“验证文本响应”会向所选 API Key 账号的指定模型发起可能计费的请求。验证固定账号，沿用生产协议转换与出站代理，不切换全局模式。结果标注日期、路径和协议；凭据或配置变化后显示过期。当前验证只覆盖非流式文本响应，不验证工具、图片、思考、原生客户端或完整流式交互；不支持官方登录账号。探测结果独立保存，不计入全局用量账本，也不能作为供应商账单。

## CLI

以下命令遵守 CLI 应用白名单，均可追加 `--json`；示例账号 ID 需替换为自己的 ID。

```bash
cc-switch-cli --app codex routing show --json
cc-switch-cli --app codex routing set policy.json --json
cc-switch-cli --app codex models profile account-a --json
cc-switch-cli --app codex models apply account-a <profile-revision> --json
cc-switch-cli --app codex models verify account-a model-name --yes --json
cc-switch-cli --app codex failover list --json
cc-switch-cli --app codex failover add account-a --json
cc-switch-cli --app codex failover reorder account-b account-a --json
cc-switch-cli --app codex failover remove account-a --json
cc-switch-cli --app codex failover health --json
cc-switch-cli --app codex failover enable --json
cc-switch-cli --app codex failover disable --json
```

策略文件示例：

```json
{
  "schemaVersion": 1,
  "strategy": "priority",
  "sessionAffinity": true,
  "priority": ["account-b", "account-a"]
}
```

`models apply` 使用 `models profile` 输出的 `revision`。`routing set` 是显式策略替换，不接收桌面编辑器的 revision 字段。未知版本、重复或不存在的账号会报错。成功退出码为 0，命令错误为 1；文本验证失败或结果已过期为 2。JSON 模式的结果或错误均写到 stdout，运行日志写到 stderr。

故障转移队列属于路由模式；聚合使用自己的模型池重试链。启用队列故障转移前先进入路由模式。排序必须包含当前队列的全部 ID，成员变化或重复输入会原子拒绝。健康状态来自已持久化请求观察，`observation: null` 表示尚无观察，不代表已经通过检查；它不是后台代理的实时半开探测状态。

## TUI

供应商页 `v` 查看模型能力档案；支持路由的应用可用 `f` 加入或移出队列、`h` 查看队列和健康状态。本地路由页 `f` 查看状态、`F` 启停故障转移、`o` 编辑完整队列顺序。聚合成员页 `p` 编辑策略、会话绑定和优先级账号 ID。保存发生冲突时保留草稿并提示刷新。
