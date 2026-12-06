import type { PresetIdentity } from "./presetIdentity";
import type { DshProviderConfig, ProviderCategory } from "@/types";
import type { PresetTheme } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";
export interface DshProviderPreset extends PresetFamilyFields {
  theme?: PresetTheme;
  name: string;
  nameKey?: string;
  providerKey: string;
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: DshProviderConfig;
  category?: ProviderCategory;
  isPartner?: boolean;
  primePartner?: boolean;
  partnerPromotionKey?: string;
  icon?: string;
  iconColor?: string;
  endpointCandidates?: string[];
}

const arkCodeLatestModels = (): DshProviderConfig["models"] => ({
  "ark-code-latest": {
    name: "Ark Code Latest",
    modalities: {
      input: ["text"],
      output: ["text"],
    },
    limit: {
      context: 128000,
      output: 16384,
    },
    reasoningEfforts: false,
  },
});

const claudeOpus55Models4 = (): DshProviderConfig["models"] => ({
  "claude-opus-5-5": {
    name: "Claude Opus 5.5",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 128000,
    },
    compat: {
      forceAdaptiveThinking: true,
    },
    reasoning: true,
    reasoningEfforts: {
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  "claude-sonnet-5-5": {
    name: "Claude Sonnet 5.5",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 128000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "claude-haiku-5-5": {
    name: "Claude Haiku 5.5",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 128000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
});

const glm53Models = (): DshProviderConfig["models"] => ({
  "glm-5.3": {
    name: "GLM-5.3",
    modalities: {
      input: ["text"],
      output: ["text"],
    },
    limit: {
      context: 1048576,
      output: 131072,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "glm-5.3-flash": {
    name: "GLM-5.3 Flash",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1048576,
      output: 131072,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
});

const qwen38MaxModels = (): DshProviderConfig["models"] => ({
  "qwen3.8-max": {
    name: "Qwen3.8 Max",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 983616,
      output: 131072,
    },
    compat: {
      thinkingFormat: "qwen",
      supportsDeveloperRole: false,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "qwen3.8-flash": {
    name: "Qwen3.8 Flash",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 983616,
      output: 131072,
    },
    compat: {
      thinkingFormat: "qwen",
      supportsDeveloperRole: false,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "qwen3.7-max": {
    name: "Qwen3.7 Max",
    modalities: {
      input: ["text"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 131072,
    },
    compat: {
      thinkingFormat: "qwen",
      supportsDeveloperRole: false,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
});

const step35Flash2603Models = (): DshProviderConfig["models"] => ({
  "step-3.5-flash-2603": {
    name: "Step 3.5 Flash 2603",
    modalities: {
      input: ["text"],
      output: ["text"],
    },
    limit: {
      context: 256000,
      output: 256000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "step-3.5-flash": {
    name: "Step 3.5 Flash",
    modalities: {
      input: ["text"],
      output: ["text"],
    },
    limit: {
      context: 256000,
      output: 256000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "step-3.7-flash": {
    name: "Step 3.7 Flash",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 256000,
      output: 256000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
  "step-5-preview": {
    name: "Step 5 Preview",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 64000,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
});

const MiniMaxM31FlashModels = (): DshProviderConfig["models"] => ({
  "MiniMax-M3.1-Flash": {
    name: "MiniMax-M3.1-Flash",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 131072,
    },
    reasoning: true,
    reasoningEfforts: {
      low: "low",
      medium: "medium",
      high: "high",
      xhigh: "xhigh",
      max: "max",
    },
  },
  "MiniMax-M3": {
    name: "MiniMax-M3",
    modalities: {
      input: ["text", "image"],
      output: ["text"],
    },
    limit: {
      context: 1000000,
      output: 131072,
    },
    reasoning: true,
    reasoningEfforts: {
      off: null,
      minimal: "minimal",
      low: "low",
      medium: "medium",
      high: "high",
    },
  },
});

export const dshProviderPresets: (DshProviderPreset & PresetIdentity)[] = [
  {
    id: "dsh-cc-switch-agentplan",
    name: "火山 Agent Plan",
    family: "volcengine",
    planKey: "agentPlan",
    providerKey: "cc-switch-agentplan",
    websiteUrl: "https://www.volcengine.com/activity/agentplan",
    apiKeyUrl: "https://www.volcengine.com/activity/agentplan",
    settingsConfig: {
      name: "火山 Agent Plan",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://ark.cn-beijing.volces.com/api/plan/v3",
        apiKey: "",
      },
      models: arkCodeLatestModels(),
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    id: "dsh-cc-switch-codingplan",
    name: "火山 Coding Plan",
    family: "volcengine",
    planKey: "codingPlan",
    providerKey: "cc-switch-codingplan",
    websiteUrl: "https://www.volcengine.com/activity/codingplan",
    apiKeyUrl: "https://www.volcengine.com/activity/codingplan",
    settingsConfig: {
      name: "火山 Coding Plan",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://ark.cn-beijing.volces.com/api/coding/v3",
        apiKey: "",
      },
      models: arkCodeLatestModels(),
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
  },
  {
    id: "dsh-cc-switch-dou-bao-seed",
    name: "Volcengine Doubao",
    family: "volcengine",
    planKey: "payg",
    nameKey: "providerForm.presets.doubaoseed",
    providerKey: "cc-switch-dou-bao-seed",
    websiteUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    settingsConfig: {
      name: "Volcengine Doubao",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://ark.cn-beijing.volces.com/api/v3",
        apiKey: "",
      },
      models: {
        "doubao-seed-2-1-pro-260915": {
          name: "Doubao Seed 2.1 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 128000,
            output: 16384,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "cn_official",
    icon: "doubao",
    iconColor: "#3370FF",
  },
  {
    id: "dsh-cc-switch-deep-seek",
    name: "DeepSeek",
    providerKey: "cc-switch-deep-seek",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    settingsConfig: {
      name: "DeepSeek",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1",
        apiKey: "",
      },
      models: {
        "deepseek-flash": {
          name: "DeepSeek V4.1 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 384000,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            high: "high",
            max: "max",
          },
        },
      },
    },
    category: "cn_official",
    icon: "deepseek",
    iconColor: "#1E88E5",
  },
  {
    id: "dsh-cc-switch-zhipu-glm",
    name: "Zhipu GLM",
    family: "zhipu",
    regionKey: "cn",
    providerKey: "cc-switch-zhipu-glm",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    settingsConfig: {
      name: "Zhipu GLM",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://open.bigmodel.cn/api/coding/paas/v4",
        apiKey: "",
      },
      models: glm53Models(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    id: "dsh-cc-switch-zhipu-glm-en",
    name: "Zhipu GLM en",
    family: "zhipu",
    regionKey: "intl",
    providerKey: "cc-switch-zhipu-glm-en",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    settingsConfig: {
      name: "Zhipu GLM en",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.z.ai/api/coding/paas/v4",
        apiKey: "",
      },
      models: glm53Models(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
  },
  {
    id: "dsh-cc-switch-qianwenai",
    name: "千问AI平台",
    family: "qianwen",
    planKey: "payg",
    providerKey: "cc-switch-qianwenai",
    websiteUrl: "https://platform.qianwenai.com/",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      name: "千问AI平台",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://maas.qianwenaiapi.com/compatible-mode/v1",
        apiKey: "",
      },
      models: {
        "qwen3.8-max": {
          name: "Qwen3.8 Max",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 983616,
            output: 131072,
          },
          compat: {
            thinkingFormat: "qwen",
            supportsDeveloperRole: false,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    id: "dsh-cc-switch-qianwenai-token-plan",
    name: "千问AI平台 Token Plan",
    family: "qianwen",
    planKey: "tokenPlan",
    providerKey: "cc-switch-qianwenai-token-plan",
    websiteUrl: "https://platform.qianwenai.com/pricing/token-plan",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      name: "千问AI平台 Token Plan",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://token-plan.maas.qianwenaiapi.com/compatible-mode/v1",
        apiKey: "",
      },
      models: {
        "qwen3.8-max": {
          name: "Qwen3.8 Max",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 983616,
            output: 131072,
          },
          compat: {
            thinkingFormat: "qwen",
            supportsDeveloperRole: false,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "qwen3.8-flash": {
          name: "Qwen3.8 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 983616,
            output: 131072,
          },
          compat: {
            thinkingFormat: "qwen",
            supportsDeveloperRole: false,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
  },
  {
    id: "dsh-cc-switch-qwencloud",
    name: "QwenCloud",
    family: "qwencloud",
    planKey: "payg",
    providerKey: "cc-switch-qwencloud",
    websiteUrl: "https://home.qwencloud.com/",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      name: "QwenCloud",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL:
          "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
        apiKey: "",
      },
      models: qwen38MaxModels(),
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "dsh-cc-switch-qwencloud-coding",
    name: "QwenCloud For Coding",
    family: "qwencloud",
    planKey: "coding",
    providerKey: "cc-switch-qwencloud-coding",
    websiteUrl: "https://www.qwencloud.com",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      name: "QwenCloud For Coding",
      kind: "custom",
      enabled: true,
      api: "anthropic-messages",
      options: {
        baseURL: "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic",
        apiKey: "",
      },
      models: {
        "qwen3.7-plus": {
          name: "Qwen3.7 Plus",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 65536,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "qwen3-coder-plus": {
          name: "Qwen3 Coder Plus",
          modalities: {
            input: ["text"],
            output: ["text"],
          },
          limit: {
            context: 131072,
            output: 65536,
          },
          reasoningEfforts: false,
        },
      },
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "dsh-cc-switch-qwencloud-token-plan",
    name: "QwenCloud Token Plan",
    family: "qwencloud",
    planKey: "tokenPlan",
    providerKey: "cc-switch-qwencloud-token-plan",
    websiteUrl: "https://www.qwencloud.com/pricing/token-plan",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      name: "QwenCloud Token Plan",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://token-plan.maas.qwencloudapi.com/compatible-mode/v1",
        apiKey: "",
      },
      models: qwen38MaxModels(),
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
  },
  {
    id: "dsh-cc-switch-step-fun",
    name: "StepFun",
    family: "stepfun",
    regionKey: "cn",
    providerKey: "cc-switch-step-fun",
    websiteUrl: "https://platform.stepfun.com/step-plan",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    settingsConfig: {
      name: "StepFun",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.stepfun.com/step_plan/v1",
        apiKey: "",
      },
      models: step35Flash2603Models(),
    },
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    id: "dsh-cc-switch-step-fun-en",
    name: "StepFun en",
    family: "stepfun",
    regionKey: "intl",
    providerKey: "cc-switch-step-fun-en",
    websiteUrl: "https://platform.stepfun.ai/step-plan",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    settingsConfig: {
      name: "StepFun en",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.stepfun.ai/step_plan/v1",
        apiKey: "",
      },
      models: step35Flash2603Models(),
    },
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
  },
  {
    id: "dsh-cc-switch-mini-max",
    name: "MiniMax",
    family: "minimax",
    regionKey: "cn",
    providerKey: "cc-switch-mini-max",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    settingsConfig: {
      name: "MiniMax",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.minimax.cn/v1",
        apiKey: "",
      },
      models: MiniMaxM31FlashModels(),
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
    id: "dsh-cc-switch-mini-max-en",
    name: "MiniMax en",
    family: "minimax",
    regionKey: "intl",
    providerKey: "cc-switch-mini-max-en",
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
    settingsConfig: {
      name: "MiniMax en",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.minimax.io/v1",
        apiKey: "",
      },
      models: MiniMaxM31FlashModels(),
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
    id: "dsh-cc-switch-xiaomi-mi-mo",
    name: "Xiaomi MiMo",
    family: "xiaomi-mimo",
    planKey: "payg",
    providerKey: "cc-switch-xiaomi-mi-mo",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    settingsConfig: {
      name: "Xiaomi MiMo",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.xiaomimimo.com/v1",
        apiKey: "",
      },
      models: {
        "mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "mimo-v2.6-flash": {
          name: "MiMo V2.6 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "mimo-v2.6-pro-ultraspeed": {
          name: "MiMo V2.6 Pro UltraSpeed",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    id: "dsh-cc-switch-xiaomi-mi-mo-token-plan-china",
    name: "Xiaomi MiMo Token Plan (China)",
    family: "xiaomi-mimo",
    planKey: "tokenPlan",
    providerKey: "cc-switch-xiaomi-mi-mo-token-plan-china",
    websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
    settingsConfig: {
      name: "Xiaomi MiMo Token Plan (China)",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://token-plan-cn.xiaomimimo.com/v1",
        apiKey: "",
      },
      models: {
        "mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "mimo-v2.6-flash": {
          name: "MiMo V2.6 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
  },
  {
    id: "dsh-cc-switch-open-code-go",
    name: "OpenCode Go",
    providerKey: "cc-switch-open-code-go",
    websiteUrl: "https://opencode.ai/go",
    apiKeyUrl: "https://opencode.ai/go",
    settingsConfig: {
      name: "OpenCode Go",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://opencode.ai/zen/go/v1",
        apiKey: "",
      },
      models: {
        "glm-5.3": {
          name: "GLM-5.3",
          modalities: {
            input: ["text"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            high: "high",
            max: "max",
          },
        },
        "glm-5.3-flash": {
          name: "GLM-5.3 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "kimi-k3.1-pro": {
          name: "Kimi K3.1 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "deepseek-v4.1-flash": {
          name: "DeepSeek V4.1 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 384000,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
            requiresReasoningContentOnAssistantMessages: true,
            thinkingFormat: "deepseek",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            high: "high",
            max: "max",
          },
        },
        "mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "qwen3.8-max": {
          name: "Qwen3.8 Max",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 983616,
            output: 131072,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "minimax-m3.1-flash": {
          name: "MiniMax-M3.1-Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "third_party",
    partnerPromotionKey: "opencode_go",
    icon: "opencode",
    iconColor: "#211E1E",
  },
  {
    id: "dsh-cc-switch-open-router",
    name: "OpenRouter",
    providerKey: "cc-switch-open-router",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    settingsConfig: {
      name: "OpenRouter",
      kind: "custom",
      enabled: true,
      api: "anthropic-messages",
      options: {
        baseURL: "https://openrouter.ai/api",
        apiKey: "",
      },
      models: {
        "anthropic/claude-opus-5.5": {
          name: "Claude Opus 5.5",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          compat: {
            forceAdaptiveThinking: true,
          },
          reasoning: true,
          reasoningEfforts: {
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
            xhigh: "xhigh",
            max: "max",
          },
        },
        "anthropic/claude-sonnet-5.5": {
          name: "Claude Sonnet 5.5",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "anthropic/claude-haiku-5.5": {
          name: "Claude Haiku 5.5",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "anthropic/claude-fable-5.1": {
          name: "Claude Fable 5.1",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          compat: {
            forceAdaptiveThinking: true,
          },
          reasoning: true,
          reasoningEfforts: {
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
            xhigh: "xhigh",
            max: "max",
          },
        },
      },
    },
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
  },
  {
    id: "dsh-cc-switch-novita-ai",
    name: "Novita AI",
    providerKey: "cc-switch-novita-ai",
    websiteUrl: "https://novita.ai",
    apiKeyUrl: "https://novita.ai",
    settingsConfig: {
      name: "Novita AI",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "https://api.novita.ai/openai",
        apiKey: "",
      },
      models: {
        "zai-org/glm-5.3": {
          name: "GLM-5.3",
          modalities: {
            input: ["text"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "zai-org/glm-5.3-flash": {
          name: "GLM-5.3 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "moonshotai/kimi-k3.1-pro": {
          name: "Kimi K3.1 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "deepseek/deepseek-v4.1-flash": {
          name: "DeepSeek V4.1 Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 384000,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "minimax/minimax-m3.1-flash": {
          name: "MiniMax-M3.1-Flash",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1000000,
            output: 128000,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "qwen/qwen3.8-max": {
          name: "Qwen3.8 Max",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 983616,
            output: 131072,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "xiaomimimo/mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 1048576,
            output: 131072,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "aggregator",
    icon: "novita",
    iconColor: "#000000",
  },
  {
    id: "dsh-cc-switch-ollama",
    name: "Ollama",
    providerKey: "cc-switch-ollama",
    websiteUrl: "https://ollama.com",
    settingsConfig: {
      name: "Ollama",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "http://localhost:11434/v1",
        apiKey: "",
      },
      models: {
        "qwen3.5": {
          name: "Qwen3.5",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 262144,
            output: 32768,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
        "gpt-oss:20b": {
          name: "GPT-OSS 20B",
          modalities: {
            input: ["text"],
            output: ["text"],
          },
          limit: {
            context: 131072,
            output: 65536,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "local",
    icon: "ollama",
  },
  {
    id: "dsh-cc-switch-lmstudio",
    name: "LM Studio",
    providerKey: "cc-switch-lmstudio",
    websiteUrl: "https://lmstudio.ai",
    settingsConfig: {
      name: "LM Studio",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "http://localhost:1234/v1",
        apiKey: "",
      },
      models: {
        "openai/gpt-oss-20b": {
          name: "GPT-OSS 20B",
          modalities: {
            input: ["text"],
            output: ["text"],
          },
          limit: {
            context: 131072,
            output: 32768,
          },
          compat: {
            supportsStore: false,
            supportsDeveloperRole: false,
            maxTokensField: "max_tokens",
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "local",
    icon: "lmstudio",
  },
  {
    id: "dsh-cc-switch-vllm",
    name: "vLLM",
    providerKey: "cc-switch-vllm",
    websiteUrl: "https://vllm.ai",
    settingsConfig: {
      name: "vLLM",
      kind: "custom",
      enabled: true,
      api: "openai-completions",
      options: {
        baseURL: "http://localhost:8000/v1",
        apiKey: "",
      },
      models: {
        "Qwen/Qwen3.6-27B": {
          name: "Qwen3.6 27B",
          modalities: {
            input: ["text", "image"],
            output: ["text"],
          },
          limit: {
            context: 262144,
            output: 32768,
          },
          reasoning: true,
          reasoningEfforts: {
            off: null,
            minimal: "minimal",
            low: "low",
            medium: "medium",
            high: "high",
          },
        },
      },
    },
    category: "local",
    icon: "vllm",
  },
  {
    id: "dsh-cc-switch-microsoft-foundry",
    name: "Microsoft Foundry",
    providerKey: "cc-switch-microsoft-foundry",
    websiteUrl: "https://azure.microsoft.com/en-us/products/ai-foundry",
    apiKeyUrl: "https://ai.azure.com/",
    settingsConfig: {
      name: "Microsoft Foundry",
      kind: "custom",
      enabled: true,
      api: "anthropic-messages",
      options: {
        baseURL: "https://YOUR_RESOURCE_NAME.services.ai.azure.com/anthropic",
        apiKey: "",
      },
      models: claudeOpus55Models4(),
    },
    category: "cloud_provider",
    icon: "azure",
    iconColor: "#0078D4",
  },
];
export const DSH_ACCOUNT_PRESET_ID = "dsh-official-account";
export const dshAccountPreset: DshProviderPreset = {
  name: "DeepSeek",
  nameKey: "dsh.account.presetName",
  providerKey: "dsh-official-account",
  websiteUrl: "https://platform.deepseek.com",
  icon: "deepseek",
  category: "official",
  settingsConfig: {
    name: "DeepSeek",
    kind: "custom",
    enabled: true,
    api: "openai-completions",
    options: {
      baseURL: "",
      apiKey: "",
    },
    models: {},
  },
};
