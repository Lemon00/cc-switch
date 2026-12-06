import type { PresetIdentity } from "./presetIdentity";
/**
 * 预设供应商配置模板
 */
import { ProviderCategory } from "../types";
import type { PresetFamilyFields } from "./presetFamilies";
export interface TemplateValueConfig {
  label: string;
  placeholder: string;
  defaultValue?: string;
  editorValue: string;
}
/**
 * 预设供应商的视觉主题配置
 */
export interface PresetTheme {
  /** 图标类型：'claude' | 'codex' | 'gemini' | 'generic' */
  icon?: "claude" | "codex" | "gemini" | "generic";
  /** 背景色（选中状态），支持 Tailwind 类名或 hex 颜色 */
  backgroundColor?: string;
  /** 文字色（选中状态），支持 Tailwind 类名或 hex 颜色 */
  textColor?: string;
}
export interface ProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string; // i18n key for localized display name
  websiteUrl: string;
  // 新增：第三方/聚合等可单独配置获取 API Key 的链接
  apiKeyUrl?: string;
  settingsConfig: object;
  isOfficial?: boolean; // 标识是否为官方预设
  isPartner?: boolean; // 标识是否为商业合作伙伴
  primePartner?: boolean; // 旧版的置顶合作伙伴标记；v7 起界面不再读取，新预设不写
  partnerPromotionKey?: string; // 合作伙伴促销信息的 i18n key
  category?: ProviderCategory; // 新增：分类
  // 新增：指定该预设所使用的 API Key 字段名（默认 ANTHROPIC_AUTH_TOKEN）
  apiKeyField?: "ANTHROPIC_AUTH_TOKEN" | "ANTHROPIC_API_KEY";
  // 新增：模板变量定义，用于动态替换配置中的值
  templateValues?: Record<string, TemplateValueConfig>; // editorValue 存储编辑器中的实时输入值
  // 新增：请求地址候选列表（用于地址管理/测速）
  endpointCandidates?: string[];
  // 新增：视觉主题配置
  theme?: PresetTheme;
  // 图标配置
  icon?: string; // 图标名称
  iconColor?: string; // 图标颜色
  // Claude API 格式（仅 Claude 供应商使用）
  // - "anthropic" (默认): Anthropic Messages API 格式，直接透传
  // - "openai_chat": OpenAI Chat Completions 格式，需要格式转换
  // - "openai_responses": OpenAI Responses API 格式，需要格式转换
  // - "gemini_native": Gemini Native generateContent API 格式，需要格式转换
  apiFormat?:
    | "anthropic"
    | "openai_chat"
    | "openai_responses"
    | "gemini_native";
  // 供应商类型标识（用于特殊供应商检测）

  // - "codex_oauth": OpenAI Codex via ChatGPT Plus/Pro 反代（需要 OAuth 认证）
  providerType?: "codex_oauth";
  // 是否需要 OAuth 认证（而非 API Key）
  requiresOAuth?: boolean;
  // 是否在 UI 中隐藏该预设（预设仍存在，仅不在列表中显示）
  hidden?: boolean;
  // 获取模型列表使用的完整 URL（覆写自动候选逻辑）
  // 缺省时后端基于 baseURL 自动尝试 /v1/models、/models 以及剥离已知兼容子路径后的变体。
  modelsUrl?: string;
}
export const providerPresets: (ProviderPreset & PresetIdentity)[] = [
  {
    id: "claude-claude-official",
    name: "Claude Official",
    websiteUrl: "https://www.anthropic.com/claude-code",
    settingsConfig: {
      env: {},
    },
    isOfficial: true, // 明确标识为官方预设
    category: "official",
    theme: {
      icon: "claude",
      backgroundColor: "#D97757",
      textColor: "#FFFFFF",
    },
    icon: "anthropic",
    iconColor: "#D4915D",
  },
  {
    id: "claude-火山-agent-plan",
    name: "火山 Agent Plan",
    family: "volcengine",
    planKey: "agentPlan",
    websiteUrl: "https://www.volcengine.com/activity/agentplan",
    apiKeyUrl: "https://www.volcengine.com/activity/agentplan",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://ark.cn-beijing.volces.com/api/plan",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "ark-code-latest",
      },
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    id: "claude-火山-coding-plan",
    name: "火山 Coding Plan",
    family: "volcengine",
    planKey: "codingPlan",
    websiteUrl: "https://www.volcengine.com/activity/codingplan",
    apiKeyUrl: "https://www.volcengine.com/activity/codingplan",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://ark.cn-beijing.volces.com/api/coding",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "ark-code-latest",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "ark-code-latest",
      },
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    id: "claude-volcengine-doubao",
    name: "Volcengine Doubao",
    family: "volcengine",
    planKey: "payg",
    nameKey: "providerForm.presets.doubaoseed",
    websiteUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://ark.cn-beijing.volces.com/api/compatible",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "doubao-seed-2-1-pro-260915",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "doubao-seed-2-1-pro-260915",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "doubao-seed-2-1-pro-260915",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "doubao-seed-2-1-pro-260915",
      },
    },
    category: "cn_official",
    icon: "doubao",
    iconColor: "#3370FF",
  },
  {
    id: "claude-siliconflow",
    name: "SiliconFlow",
    family: "siliconflow",
    regionKey: "cn",
    websiteUrl: "https://siliconflow.cn",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.siliconflow.cn",
        ANTHROPIC_AUTH_TOKEN: "",
        // 国内站 M2.5 已于 2026-09-11 下线，与 Codex/OpenCode 同换 V4 Flash（1M）
        ANTHROPIC_MODEL: "deepseek-ai/DeepSeek-V4-Flash[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "deepseek-ai/DeepSeek-V4-Flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek-ai/DeepSeek-V4-Flash[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "deepseek-ai/DeepSeek-V4-Flash[1m]",
      },
    },
    category: "aggregator",
    icon: "siliconflow",
    iconColor: "#6E29F6",
  },
  {
    id: "claude-siliconflow-en",
    name: "SiliconFlow en",
    family: "siliconflow",
    regionKey: "intl",
    websiteUrl: "https://siliconflow.com",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.siliconflow.com",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "MiniMaxAI/MiniMax-M3[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "MiniMaxAI/MiniMax-M3[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "MiniMaxAI/MiniMax-M3[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "MiniMaxAI/MiniMax-M3[1m]",
      },
    },
    category: "aggregator",
    icon: "siliconflow",
    iconColor: "#000000",
  },
  {
    id: "claude-gemini-native",
    name: "Gemini Native",
    websiteUrl: "https://ai.google.dev/gemini-api",
    apiKeyUrl: "https://aistudio.google.com/app/apikey",
    apiKeyField: "ANTHROPIC_API_KEY",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://generativelanguage.googleapis.com",
        ANTHROPIC_API_KEY: "",
        ANTHROPIC_MODEL: "gemini-3.8-flash",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "gemini-3.8-flash",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "gemini-3.8-flash",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "gemini-3.8-flash",
      },
    },
    category: "third_party",
    apiFormat: "gemini_native",
    endpointCandidates: ["https://generativelanguage.googleapis.com"],
    icon: "gemini",
    iconColor: "#4285F4",
  },
  {
    id: "claude-deepseek",
    name: "DeepSeek",
    websiteUrl: "https://platform.deepseek.com",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.deepseek.com/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "deepseek-flash[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "deepseek-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek-flash[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "deepseek-flash[1m]",
      },
    },
    category: "cn_official",
    // Anthropic 兼容层挂在 /anthropic 子路径；/models 是根上独立端点
    modelsUrl: "https://api.deepseek.com/models",
    icon: "deepseek",
    iconColor: "#1E88E5",
  },
  {
    id: "claude-opencode-go",
    name: "OpenCode Go",
    family: "opencode",
    planKey: "coding",
    websiteUrl: "https://opencode.ai/go",
    apiKeyUrl: "https://opencode.ai/go",
    partnerPromotionKey: "opencode_go",
    // Go 网关 /v1/messages 只认 x-api-key（Bearer 被静默忽略），
    // 必须用 ANTHROPIC_API_KEY，不能换回 ANTHROPIC_AUTH_TOKEN。
    // 直连 Anthropic 端点可用除 grok-4.5 外的全部 Go 模型；
    // Chat 组模型（DeepSeek/GLM/Kimi 等）依赖网关服务端格式转换（未见文档承诺）。
    apiKeyField: "ANTHROPIC_API_KEY",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://opencode.ai/zen/go",
        ANTHROPIC_API_KEY: "",
        ANTHROPIC_MODEL: "deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "deepseek-v4.1-flash[1m]",
      },
    },
    category: "third_party",
    endpointCandidates: ["https://opencode.ai/zen/go"],
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    id: "claude-opencode-zen",
    // Zen 按量网关：Claude 模型原生走 /v1/messages，直连不需要路由。
    // 和 Go 一样只认 x-api-key（Bearer 报 Missing API key）。
    // 免费模型只能在 OpenCode 里用（外部调用 403 FreeTierError），默认不用。
    name: "OpenCode Zen",
    family: "opencode",
    planKey: "payg",
    websiteUrl: "https://opencode.ai/zen",
    apiKeyUrl: "https://opencode.ai/auth",
    apiKeyField: "ANTHROPIC_API_KEY",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://opencode.ai/zen",
        ANTHROPIC_API_KEY: "",
        ANTHROPIC_MODEL: "claude-sonnet-5-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "claude-haiku-5-5",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "claude-sonnet-5-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "claude-opus-5-5",
      },
    },
    category: "aggregator",
    endpointCandidates: ["https://opencode.ai/zen"],
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    id: "claude-zhipu-glm",
    name: "Zhipu GLM",
    family: "zhipu",
    regionKey: "cn",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://open.bigmodel.cn/api/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "glm-5.3[1m]",
      },
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    id: "claude-zhipu-glm-en",
    name: "Zhipu GLM en",
    family: "zhipu",
    regionKey: "intl",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.z.ai/api/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "glm-5.3[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "glm-5.3[1m]",
      },
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    id: "claude-千问ai平台",
    name: "千问AI平台",
    family: "qianwen",
    planKey: "payg",
    websiteUrl: "https://platform.qianwenai.com/",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://maas.qianwenaiapi.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "qwen3.8-max[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.8-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.8-max[1m]",
        // 模型 id 非 claude-* 时 Claude Code 按 200K 默认窗口处理：各档带
        // [1m]（表单预勾，优先于下面的值）；这里保留官方钉的值兜底取消
        // 勾选或换成未勾模型的档位：qwen3.8 系 context_window = 983616
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "983616",
      },
    },
    category: "cn_official",
    endpointCandidates: [
      "https://maas.qianwenaiapi.com/apps/anthropic",
      "https://dashscope.aliyuncs.com/apps/anthropic",
    ],
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    id: "claude-千问ai平台-coding-plan",
    name: "千问AI平台 Coding Plan",
    family: "qianwen",
    planKey: "codingPlan",
    websiteUrl: "https://bailian.console.aliyun.com",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://coding.dashscope.aliyuncs.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
      },
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    id: "claude-千问ai平台-token-plan",
    name: "千问AI平台 Token Plan",
    family: "qianwen",
    planKey: "tokenPlan",
    websiteUrl: "https://platform.qianwenai.com/pricing/token-plan",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://token-plan.maas.qianwenaiapi.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "qwen3.8-max[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.8-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.8-max[1m]",
        // 官方 Token Plan 配置同样钉窗口：qwen3.8 系 context_window = 983616；
        // 各档带 [1m] 时以标记为准，这里兜底未勾 1M 的档位
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "983616",
      },
    },
    category: "cn_official",
    endpointCandidates: [
      "https://token-plan.maas.qianwenaiapi.com/apps/anthropic",
      "https://token-plan.cn-beijing.maas.aliyuncs.com/apps/anthropic",
    ],
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    id: "claude-qwencloud",
    name: "QwenCloud",
    family: "qwencloud",
    planKey: "payg",
    websiteUrl: "https://home.qwencloud.com/",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://ap-southeast-1.maas.qwencloudapi.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "qwen3.8-max[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.8-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.8-max[1m]",
      },
    },
    category: "cn_official",
    endpointCandidates: [
      "https://ap-southeast-1.maas.qwencloudapi.com/apps/anthropic",
      "https://dashscope-intl.aliyuncs.com/apps/anthropic",
    ],
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "claude-qwencloud-for-coding",
    name: "QwenCloud For Coding",
    family: "qwencloud",
    planKey: "coding",
    websiteUrl: "https://www.qwencloud.com",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.7-plus[1m]",
      },
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "claude-qwencloud-token-plan",
    name: "QwenCloud Token Plan",
    family: "qwencloud",
    planKey: "tokenPlan",
    websiteUrl: "https://www.qwencloud.com/pricing/token-plan",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://token-plan.maas.qwencloudapi.com/apps/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "qwen3.8-max[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.8-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.7-plus[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.8-max[1m]",
        // 官方 Claude Code 配置钉的窗口：qwen3.8 系 context_window = 983616；
        // 各档带 [1m] 时以标记为准，这里兜底未勾 1M 的档位
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "983616",
      },
    },
    category: "cn_official",
    endpointCandidates: [
      "https://token-plan.maas.qwencloudapi.com/apps/anthropic",
      "https://token-plan.ap-southeast-1.maas.aliyuncs.com/apps/anthropic",
    ],
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "claude-stepfun",
    name: "StepFun",
    family: "stepfun",
    regionKey: "cn",
    websiteUrl: "https://platform.stepfun.com/step-plan",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.stepfun.com/step_plan",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "step-5-preview",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "step-5-preview",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "step-5-preview",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "step-5-preview",
      },
    },
    category: "cn_official",
    endpointCandidates: ["https://api.stepfun.com/step_plan"],
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    id: "claude-stepfun-en",
    name: "StepFun en",
    family: "stepfun",
    regionKey: "intl",
    websiteUrl: "https://platform.stepfun.ai/step-plan",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.stepfun.ai/step_plan",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "step-3.5-flash-2603",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "step-3.5-flash-2603",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "step-3.5-flash-2603",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "step-3.5-flash-2603",
      },
    },
    category: "cn_official",
    endpointCandidates: ["https://api.stepfun.ai/step_plan"],
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    id: "claude-minimax",
    name: "MiniMax",
    family: "minimax",
    regionKey: "cn",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.minimax.cn/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        CLAUDE_CODE_AUTO_COMPACT_WINDOW: "1000000",
        ANTHROPIC_MODEL: "MiniMax-M4[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "MiniMax-M4[1m]",
        // M4 is the big model (Sonnet/Opus); M3.1-Flash is the small model (Haiku)
        ANTHROPIC_DEFAULT_OPUS_MODEL: "MiniMax-M4[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "MiniMax-M3.1-Flash[1m]",
      },
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    id: "claude-minimax-en",
    name: "MiniMax en",
    family: "minimax",
    regionKey: "intl",
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.minimax.io/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        CLAUDE_CODE_AUTO_COMPACT_WINDOW: "1000000",
        ANTHROPIC_MODEL: "MiniMax-M4[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "MiniMax-M4[1m]",
        // M4 is the big model (Sonnet/Opus); M3.1-Flash is the small model (Haiku)
        ANTHROPIC_DEFAULT_OPUS_MODEL: "MiniMax-M4[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "MiniMax-M3.1-Flash[1m]",
      },
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
  },
  {
    id: "claude-openrouter",
    name: "OpenRouter",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://openrouter.ai/api",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "anthropic/claude-sonnet-5.5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "anthropic/claude-haiku-5.5",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "anthropic/claude-sonnet-5.5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "anthropic/claude-opus-5.5",
      },
    },
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
  },
  {
    id: "claude-novita-ai",
    name: "Novita AI",
    websiteUrl: "https://novita.ai",
    apiKeyUrl: "https://novita.ai",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.novita.ai/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "zai-org/glm-5.3",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "zai-org/glm-5.3-flash",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "zai-org/glm-5.3",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "zai-org/glm-5.3",
      },
    },
    category: "aggregator",
    endpointCandidates: ["https://api.novita.ai/anthropic"],
    // Anthropic 兼容层在 /anthropic 子路径，OpenAI 侧却在 /openai/v1；剥后缀
    // 后的根路径没有 /models（实测 404），通用候选够不到，故覆写
    modelsUrl: "https://api.novita.ai/openai/v1/models",
    icon: "novita",
    iconColor: "#000000",
  },
  {
    id: "claude-ollama",
    name: "Ollama",
    websiteUrl: "https://ollama.com",
    // 本机 Ollama（docs.ollama.com/integrations/claude-code，2026-10-14 核对）：
    // /v1/messages 自 v0.14.0 起支持，服务端不校验 Key，官方写法是
    // AUTH_TOKEN=ollama、ANTHROPIC_API_KEY 置空；默认只监听 127.0.0.1:11434
    //（OLLAMA_HOST 可改）。模型由用户自己 ollama pull：qwen3.5 是官方示例，
    // 换成自己已下载的模型，或用「获取模型」从 /v1/models 拉取（id 带 :latest
    // 等 tag）。实际窗口受服务端限制：显存低于 24 GiB 时默认只有 4k，官方要求
    // 编程工具至少 64k（OLLAMA_CONTEXT_LENGTH=64000 ollama serve，
    // docs.ollama.com/context-length）。兼容层不支持 cache_control、
    // count_tokens 与 tool_choice（docs.ollama.com/api/anthropic-compatibility）
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "http://localhost:11434",
        ANTHROPIC_AUTH_TOKEN: "ollama",
        ANTHROPIC_API_KEY: "",
        ANTHROPIC_MODEL: "qwen3.5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "qwen3.5",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "qwen3.5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "qwen3.5",
      },
    },
    category: "local",
    endpointCandidates: ["http://localhost:11434", "http://127.0.0.1:11434"],
    icon: "ollama",
  },
  {
    id: "claude-lm-studio",
    name: "LM Studio",
    websiteUrl: "https://lmstudio.ai",
    // 本机 LM Studio（lmstudio.ai/docs/integrations/claude-code，2026-10-14
    // 核对）：Anthropic 兼容 /v1/messages 自 0.4.1 起支持，base 不带 /v1。默认
    // 不鉴权，官方写法 AUTH_TOKEN=lmstudio，预填该占位值；开启 Require
    // Authentication 后换成 App 里创建的 API Token（x-api-key 与 Bearer 都认，
    // lmstudio.ai/docs/developer/core/authentication）。官方另建议
    // CLAUDE_CODE_ATTRIBUTION_HEADER=0，它不是关键 / 独有字段，写进预设不生效，
    // 需自行加到全局设置。模型由用户自己下载：openai/gpt-oss-20b 是官方示例，
    // 换成自己已下载的模型 ID，或用「获取模型」从 /v1/models 拉取。已知问题
    //（lmstudio-bug-tracker #2164、#2220，仍未关）：0.4.19 Build 2 起 Qwen 停在
    // 一句话、0.4.20 起 gpt-oss-120b 报 grammar 400，撞上时可改 openai_chat +
    // http://localhost:1234/v1 走路由
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "http://localhost:1234",
        ANTHROPIC_AUTH_TOKEN: "lmstudio",
        ANTHROPIC_MODEL: "openai/gpt-oss-20b",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "openai/gpt-oss-20b",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "openai/gpt-oss-20b",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "openai/gpt-oss-20b",
        // 模型 id 非 claude-* 时 Claude Code 按 200K 默认窗口处理，钉住
        // gpt-oss-20b 的原生值 131072。实际窗口受 LM Studio 加载模型时的
        // context length 限制（UI 设置或 lms load --context-length），官方要求
        // 至少约 25K；加载窗口更小时此值要一起调小
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "131072",
      },
    },
    category: "local",
    icon: "lmstudio",
    endpointCandidates: ["http://localhost:1234", "http://127.0.0.1:1234"],
  },
  {
    id: "claude-llama-cpp",
    name: "llama.cpp",
    websiteUrl: "https://github.com/ggml-org/llama.cpp",
    // 本机 llama-server（github.com/ggml-org/llama.cpp/blob/master/tools/server/
    // README.md，2026-10-14 核对）：Anthropic 兼容 /v1/messages 自 b7187 起支持
    //（PR #17570），只有带 /v1 的路由，base 不带 /v1；工具调用需要的 jinja 自
    // b7170 起默认开启，不用再加 --jinja。默认端口自 b11521（PR #30159，
    // 2026-10-09）起为 9931，v0.6.0 及更早、Homebrew 与 Docker 镜像仍是 8080，
    // 见候选地址；默认只监听 IPv4 的 127.0.0.1，故不写 localhost。不带
    // --api-key 启动时不校验 Key，预填占位值 no-key（同 README 示例）；带了
    // --api-key 就填那个值（Bearer 与 x-api-key 都认）。server 会归一化
    // x-anthropic-billing-header 里每次变化的 cch=，前缀缓存不受影响（PR #21793）。
    // 模型由用户自己下载：默认取 ggml-org 官方 GGUF 的 Qwen3-Coder 30B A3B
    //（llama-server -hf 拉取后 /v1/models 的 id 即此值），换成自己已下载的模型，
    // 或用「获取模型」从 /v1/models 拉取；单模型启动时 model 字段被忽略，
    // router 模式（启动不带 -m / -hf）须与 /v1/models 的 id 一致。模型 id 非
    // claude-* 时 Claude Code 按 200K 默认窗口处理，而本地实际窗口受 -c / --fit /
    // -np 限制（以 /v1/models 的 meta.n_ctx 为准），更小时自行加
    // CLAUDE_CODE_MAX_CONTEXT_TOKENS 钉成实际值
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "http://127.0.0.1:9931",
        ANTHROPIC_AUTH_TOKEN: "no-key",
        ANTHROPIC_MODEL: "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
        ANTHROPIC_DEFAULT_HAIKU_MODEL:
          "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
        ANTHROPIC_DEFAULT_SONNET_MODEL:
          "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
        ANTHROPIC_DEFAULT_OPUS_MODEL:
          "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF",
      },
    },
    category: "local",
    icon: "llamacpp",
    endpointCandidates: ["http://127.0.0.1:9931", "http://127.0.0.1:8080"],
  },
  {
    id: "claude-vllm",
    name: "vLLM",
    websiteUrl: "https://vllm.ai",
    // 本机 vllm serve（docs.vllm.ai/en/stable/serving/integrations/claude_code，
    // v0.31.0 源码，2026-10-14 核对）：Anthropic 兼容 /v1/messages 自 v0.11.1
    // 起支持，与 OpenAI 接口同端口，base 不带 /v1；Claude Code 2.1.154 起在
    // messages 里带 system 角色，v0.23.0 之前报 400（PR #44283），故要求
    // vLLM ≥ 0.23.0；0.17.1 之后会自动剥掉 Claude Code 注入的逐请求 hash，
    // 前缀缓存不受影响，不用设 CLAUDE_CODE_ATTRIBUTION_HEADER。默认端口 8000，
    // 不带 --host 时监听全部 IPv4 网卡，建议加 --host 127.0.0.1。不带 --api-key
    // 时不校验 Key，预填官方占位值 dummy；带了就填那个值（只认 Bearer，不认
    // x-api-key，默认的 AUTH_TOKEN 正好是 Bearer）。工具调用要启动时加
    // --enable-auto-tool-choice 与 --tool-call-parser，推荐命令（Qwen 模型卡）：
    // vllm serve Qwen/Qwen3.6-27B --max-model-len 262144 --reasoning-parser qwen3
    // --enable-auto-tool-choice --tool-call-parser qwen3_coder。兼容层不支持
    // PDF document 块，cache_control 被忽略。模型由用户自己下载：默认取 vLLM
    // Codex 接入页的示例 Qwen/Qwen3.6-27B，模型 ID 须与 /v1/models 返回的一致
    //（没传 --served-model-name 时就是 HF 仓库名），换成自己的模型，或用
    // 「获取模型」从 /v1/models 拉取。模型 id 非 claude-* 时 Claude Code 按 200K
    // 默认窗口处理，而本地实际窗口受 --max-model-len 限制，更小时自行加
    // CLAUDE_CODE_MAX_CONTEXT_TOKENS 钉成实际值
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "http://localhost:8000",
        ANTHROPIC_AUTH_TOKEN: "dummy",
        ANTHROPIC_MODEL: "Qwen/Qwen3.6-27B",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "Qwen/Qwen3.6-27B",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "Qwen/Qwen3.6-27B",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "Qwen/Qwen3.6-27B",
      },
    },
    category: "local",
    icon: "vllm",
    endpointCandidates: ["http://localhost:8000", "http://127.0.0.1:8000"],
  },
  {
    id: "claude-microsoft-foundry",
    name: "Microsoft Foundry",
    websiteUrl: "https://azure.microsoft.com/en-us/products/ai-foundry",
    // Key 和 Target URI 都在 Foundry 门户 Build → Models → 部署的 Details 标签页
    //（Azure 门户里是资源的 Keys and Endpoint），没有直达 Key 的页面
    apiKeyUrl: "https://ai.azure.com/",
    // 原名 Azure AI Foundry。官方部署文档（learn.microsoft.com/en-us/azure/
    // foundry/foundry-models/how-to/use-foundry-models-claude，2026-10-14 核对）：
    // base 为 https://<资源名>.services.ai.azure.com/anthropic、不带 /v1（实测
    // /anthropic/v1/messages 无 Key 401，少了 /v1 则 404），资源名由用户填。
    // REST 示例发 x-api-key，Anthropic 文档（platform.claude.com/docs/en/
    // build-with-claude/claude-in-microsoft-foundry）与官方 foundry-sdk 同，故
    // Key 填 ANTHROPIC_API_KEY；Hermes 有用户报 x-api-key 401、Bearer 可用
    //（hermes-agent #26970 / #29414），未经真 Key 实测。模型名填的是部署名，
    // 默认等于模型 ID，部署后不能改，自定义了名字须同步改；Mythos 系列只认
    // Entra，不收。走 ANTHROPIC_BASE_URL 时 Claude Code 当普通网关，而
    // cloud_provider 不会自动补 AUTO_MODE_SERVER=0，故手写。Foundry 不支持
    // Models API（文档同上），「获取模型列表」会失败，不写 modelsUrl。原生
    // CLAUDE_CODE_USE_FOUNDRY 模式没有 BASE_URL，走不了本地路由，不用。须付费
    // Azure 订阅并在 Marketplace 订阅 Claude，学生、试用、CSP 订阅不可用；开了
    // ZDR 的订阅调用 Covered Model 返回 400
    apiKeyField: "ANTHROPIC_API_KEY",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://${AZURE_RESOURCE_NAME}.services.ai.azure.com/anthropic",
        ANTHROPIC_API_KEY: "",
        ANTHROPIC_MODEL: "claude-opus-5-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "claude-haiku-5-5",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "claude-sonnet-5-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "claude-opus-5-5",
        CLAUDE_CODE_AUTO_MODE_SERVER: "0",
      },
    },
    category: "cloud_provider",
    templateValues: {
      AZURE_RESOURCE_NAME: {
        label: "Azure Resource Name",
        placeholder: "my-foundry-resource",
        editorValue: "",
      },
    },
    icon: "azure",
    iconColor: "#0078D4",
  },
  {
    id: "claude-mistral-ai",
    name: "Mistral AI",
    websiteUrl: "https://mistral.ai",
    apiKeyUrl: "https://console.mistral.ai/api-keys",
    // 官方 OpenAPI（docs.mistral.ai/openapi.yaml，2026-10-14 核对）只列
    // /v1/chat/completions，鉴权为 Bearer。/v1/messages 与 /v1/responses 无 Key
    // 实测 401（不是 404，网关配了路由），但文档与 changelog 均未提，未经真 Key
    // 实测前只走 openai_chat 路由；base 不带 /v1，适配器自拼
    // /v1/chat/completions（同 Nebius）。模型取官方模型表（docs.mistral.ai/
    // models.md 同日），用固定版本 ID：主力 Mistral Medium 3.5、haiku 档
    // Mistral Small 4，均为 GA。Devstral 全系已下线（官方替代即这两款）；
    // Codestral 定位补全 / FIM，不做 Agent 主力。ChatCompletionRequest 不收
    // 额外字段且没有 stream_options，转换层给流式请求加的
    // stream_options.include_usage 会不会被 422 拒、开推理后 content 变成
    // thinking/text 分块数组能否解析，均未经真 Key 实测。/v1/models 无 Key 401，
    // 默认探测即可，不写 modelsUrl
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.mistral.ai",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "mistral-medium-3-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "mistral-small-2603",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "mistral-medium-3-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "mistral-medium-3-5",
        // 两款窗口官方只写「256k」（模型卡 docs.mistral.ai/models/
        // mistral-medium-3-5-26-04.md、mistral-small-4-0-26-03.md 同日），规则是
        // prompt + max_tokens ≤ 窗口；models.dev 记 262144，取较小的 256000 钉住
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "256000",
        CLAUDE_CODE_AUTO_COMPACT_WINDOW: "256000",
      },
    },
    category: "cn_official",
    apiFormat: "openai_chat",
    endpointCandidates: ["https://api.mistral.ai"],
    icon: "mistral",
    // 先隐藏：上面两条转换层风险（stream_options 可能 422、推理分块数组）
    // 真 Key 冒烟通过前不在列表里展示
    hidden: true,
  },
  {
    id: "claude-cloudflare-ai-gateway",
    name: "Cloudflare AI Gateway",
    websiteUrl: "https://developers.cloudflare.com/ai-gateway/",
    // 网关设置页 dash.cloudflare.com/?to=/:account/ai/ai-gateway 也能建 token
    //（developers.cloudflare.com/ai-gateway/get-started，2026-10-14 核对）
    apiKeyUrl: "https://dash.cloudflare.com/profile/api-tokens",
    // 走厂商原生透传端点：base 为 https://gateway.ai.cloudflare.com/v1/<账户 ID>/
    // <网关 ID>/anthropic、不带 /v1（官方 Claude Code 接入页 developers.
    // cloudflare.com/ai-gateway/integrations/coding-agents/claude-code，
    // 2026-10-14 核对）。该页写法是 ANTHROPIC_API_KEY 填网关 token 再加
    // ANTHROPIC_CUSTOM_HEADERS 的 cf-aig-authorization 头，但本地路由不转发自定义
    // 头，靠它鉴权的卡进路由会 401；官方 Claude Desktop 接入页（…/coding-agents/
    // claude-desktop 同日）对同一端点写的是 Bearer 直接带网关 token（Key 是自己
    // 的 Anthropic Key 时才另加该头），故用默认的 AUTH_TOKEN 发 Bearer，只填一次
    // token、路由模式也能用。未经真 Key 实测：Unified Billing 页说请求带了厂商
    // Key 会原样转给厂商，Bearer 网关 token 会不会被当成 Anthropic Key 转发。
    // 网关 ID 默认 default（首个带鉴权的请求自动创建，get-started 同日），token
    // 须有 AI Gateway Run 权限。走 Unified Billing 预充值（充值收 5%，推理按厂商
    // 原价）或 BYOK 存自家 Key。模型用 Anthropic 原生连字符 ID（点号 ID 属于 REST
    // 统一 API，这里不用），三款窗口均 1M（developers.cloudflare.com/ai/models
    // 同日）。走 ANTHROPIC_BASE_URL 时 Claude Code 当普通网关，而 cloud_provider
    // 不会自动补 AUTO_MODE_SERVER=0，故手写（同 Microsoft Foundry）
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://gateway.ai.cloudflare.com/v1/${ACCOUNT_ID}/${GATEWAY_ID}/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "claude-sonnet-5-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "claude-haiku-5-5",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "claude-sonnet-5-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "claude-opus-5-5",
        CLAUDE_CODE_AUTO_MODE_SERVER: "0",
      },
    },
    category: "cloud_provider",
    templateValues: {
      ACCOUNT_ID: {
        label: "Account ID",
        placeholder: "32-character account ID",
        editorValue: "",
      },
      GATEWAY_ID: {
        label: "Gateway ID",
        placeholder: "default",
        defaultValue: "default",
        editorValue: "default",
      },
    },
    icon: "cloudflare",
  },
  {
    id: "claude-codex",
    name: "Codex",
    websiteUrl: "https://openai.com/chatgpt/pricing",
    settingsConfig: {
      env: {
        // base_url 由代理后端强制重写为 chatgpt.com/backend-api/codex
        // 用户无需配置
        ANTHROPIC_BASE_URL: "https://chatgpt.com/backend-api/codex",
        ANTHROPIC_MODEL: "gpt-5.6-sol",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "gpt-5.6-luna",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "gpt-5.6-sol",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "gpt-5.6-sol",
        // Claude Code falls back to a 200K context window for unrecognized
        // non-Claude model ids. The ChatGPT Codex backend catalogs gpt-5.6-sol
        // at a 272K window (Codex budgets 95% of it), not the 1.05M API window;
        // it was 372K until mid-2026 (openai/codex#31860). Same cap as every
        // GPT window CC Switch fills (GPT_CONTEXT_WINDOW_CAP). Pin both knobs:
        // the compact window equals min(model window, value), and the routing
        // alias gets a 1M model window, so the compact window is what keeps the
        // trigger under the backend's limit.
        // Tweak these directly in the JSON editor; no form fields on purpose.
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "272000",
        CLAUDE_CODE_AUTO_COMPACT_WINDOW: "272000",
      },
    },
    category: "third_party",
    apiFormat: "openai_responses",
    providerType: "codex_oauth",
    requiresOAuth: true,
    icon: "openai",
    iconColor: "#000000",
  },
  {
    id: "claude-openai-api",
    // OpenAI 平台 API Key（按量计费，和上面 ChatGPT 登录的「Codex」卡是两套额度），
    // 经路由转成 Responses 发往 /v1/responses。
    name: "OpenAI API",
    websiteUrl: "https://platform.openai.com",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.openai.com",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "gpt-6.1-sol",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "gpt-6-luna",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "gpt-6.1-sol",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "gpt-6.1-sol",
        // 非 Claude 模型名 Claude Code 按 200K 算；272K 以上 OpenAI 按长上下文档加价，
        // 同「Codex」卡钉两个值（GPT_CONTEXT_WINDOW_CAP）。
        CLAUDE_CODE_MAX_CONTEXT_TOKENS: "272000",
        CLAUDE_CODE_AUTO_COMPACT_WINDOW: "272000",
      },
    },
    category: "cn_official",
    apiFormat: "openai_responses",
    endpointCandidates: ["https://api.openai.com"],
    icon: "openai",
    iconColor: "#00A67E",
  },
  {
    id: "claude-xiaomi-mimo",
    name: "Xiaomi MiMo",
    family: "xiaomi-mimo",
    planKey: "payg",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.xiaomimimo.com/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "mimo-v2.6-pro[1m]",
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    id: "claude-xiaomi-mimo-token-plan-china",
    name: "Xiaomi MiMo Token Plan (China)",
    family: "xiaomi-mimo",
    planKey: "tokenPlan",
    websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://token-plan-cn.xiaomimimo.com/anthropic",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "mimo-v2.6-pro[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "mimo-v2.6-pro[1m]",
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    id: "claude-aws-bedrock-aksk",
    name: "AWS Bedrock (AKSK)",
    family: "aws-bedrock",
    planKey: "aksk",
    websiteUrl: "https://aws.amazon.com/bedrock/",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://bedrock-runtime.${AWS_REGION}.amazonaws.com",
        AWS_ACCESS_KEY_ID: "${AWS_ACCESS_KEY_ID}",
        AWS_SECRET_ACCESS_KEY: "${AWS_SECRET_ACCESS_KEY}",
        AWS_REGION: "${AWS_REGION}",
        ANTHROPIC_MODEL: "global.anthropic.claude-opus-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL:
          "global.anthropic.claude-haiku-4-5-20251001-v1:0",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "global.anthropic.claude-sonnet-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "global.anthropic.claude-opus-5",
        CLAUDE_CODE_USE_BEDROCK: "1",
      },
    },
    category: "cloud_provider",
    templateValues: {
      AWS_REGION: {
        label: "AWS Region",
        placeholder: "us-west-2",
        editorValue: "us-west-2",
      },
      AWS_ACCESS_KEY_ID: {
        label: "Access Key ID",
        placeholder: "AKIA...",
        editorValue: "",
      },
      AWS_SECRET_ACCESS_KEY: {
        label: "Secret Access Key",
        placeholder: "your-secret-key",
        editorValue: "",
      },
    },
    icon: "aws",
    iconColor: "#FF9900",
  },
  {
    id: "claude-aws-bedrock-api-key",
    name: "AWS Bedrock (API Key)",
    family: "aws-bedrock",
    planKey: "apiKey",
    websiteUrl: "https://aws.amazon.com/bedrock/",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL:
          "https://bedrock-runtime.${AWS_REGION}.amazonaws.com",
        // Claude Code 只从这个变量读 Bedrock API Key，顶层 apiKey 它不认
        AWS_BEARER_TOKEN_BEDROCK: "",
        AWS_REGION: "${AWS_REGION}",
        ANTHROPIC_MODEL: "global.anthropic.claude-opus-5",
        ANTHROPIC_DEFAULT_HAIKU_MODEL:
          "global.anthropic.claude-haiku-4-5-20251001-v1:0",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "global.anthropic.claude-sonnet-5",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "global.anthropic.claude-opus-5",
        CLAUDE_CODE_USE_BEDROCK: "1",
      },
    },
    category: "cloud_provider",
    templateValues: {
      AWS_REGION: {
        label: "AWS Region",
        placeholder: "us-west-2",
        editorValue: "us-west-2",
      },
    },
    icon: "aws",
    iconColor: "#FF9900",
  },
  {
    id: "claude-command-code",
    name: "Command Code",
    websiteUrl: "https://commandcode.ai",
    apiKeyUrl: "https://commandcode.ai/settings/keys",
    settingsConfig: {
      env: {
        ANTHROPIC_BASE_URL: "https://api.commandcode.ai/provider",
        ANTHROPIC_AUTH_TOKEN: "",
        ANTHROPIC_MODEL: "deepseek/deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_HAIKU_MODEL: "deepseek/deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_SONNET_MODEL: "deepseek/deepseek-v4.1-flash[1m]",
        ANTHROPIC_DEFAULT_OPUS_MODEL: "deepseek/deepseek-v4.1-flash[1m]",
      },
    },
    category: "third_party",
    apiFormat: "openai_chat",
    endpointCandidates: ["https://api.commandcode.ai/provider"],
    modelsUrl: "https://api.commandcode.ai/provider/v1/models",
    icon: "commandcode",
  },
];
