import type { PresetIdentity } from "./presetIdentity";
import type { OpenCodeProviderConfig, ProviderCategory } from "../types";
import type { PresetTheme, TemplateValueConfig } from "./claudeProviderPresets";
import type { PresetFamilyFields } from "./presetFamilies";
export interface OpenCodeProviderPreset extends PresetFamilyFields {
  name: string;
  nameKey?: string; // i18n key for localized display name
  websiteUrl: string;
  apiKeyUrl?: string;
  settingsConfig: OpenCodeProviderConfig;
  isOfficial?: boolean;
  isPartner?: boolean;
  primePartner?: boolean; // 旧版的置顶合作伙伴标记；v7 起界面不再读取，新预设不写
  partnerPromotionKey?: string;
  category?: ProviderCategory;
  templateValues?: Record<string, TemplateValueConfig>;
  theme?: PresetTheme;
  icon?: string;
  iconColor?: string;
  isCustomTemplate?: boolean;
}
export const opencodePackages = [
  { value: "aisdk:@ai-sdk/openai", label: "OpenAI Responses" },
  { value: "aisdk:@ai-sdk/openai-compatible", label: "OpenAI Compatible" },
  { value: "aisdk:@ai-sdk/anthropic", label: "Anthropic" },
  { value: "aisdk:@ai-sdk/amazon-bedrock", label: "Amazon Bedrock" },
  { value: "aisdk:@ai-sdk/google", label: "Google (Gemini)" },
] as const;
export interface PresetModelVariant {
  id: string;
  name?: string;
  contextLimit?: number;
  outputLimit?: number;
  modalities?: {
    input: string[];
    output: string[];
  };
  options?: Record<string, unknown>;
  variants?: Record<string, Record<string, unknown>>;
}
// MiniMax-M3.1-Flash 的思考不可关：禁用 OpenCode 自带的 none 档，
// 并把 effort 档位（low…max）直接传给接口。
const MINIMAX_M31_VARIANTS = {
  none: { disabled: true },
  low: { reasoningEffort: "low" },
  medium: { reasoningEffort: "medium" },
  high: { reasoningEffort: "high" },
  xhigh: { reasoningEffort: "xhigh" },
  max: { reasoningEffort: "max" },
};
export const OPENCODE_PRESET_MODEL_VARIANTS: Record<
  string,
  PresetModelVariant[]
> = {
  "@ai-sdk/openai-compatible": [
    {
      id: "MiniMax-M4",
      name: "MiniMax M4",
      contextLimit: 1000000,
      outputLimit: 131072,
      modalities: { input: ["text", "image"], output: ["text"] },
      variants: MINIMAX_M31_VARIANTS,
    },
    {
      id: "MiniMax-M3.1-Flash",
      name: "MiniMax M3.1 Flash",
      contextLimit: 1000000,
      outputLimit: 131072,
      modalities: { input: ["text", "image"], output: ["text"] },
      variants: MINIMAX_M31_VARIANTS,
    },
    {
      id: "glm-5.1",
      name: "GLM 5.1",
      contextLimit: 204800,
      outputLimit: 131072,
      modalities: { input: ["text"], output: ["text"] },
    },
    {
      id: "step-3.5-flash-2603",
      name: "Step 3.5 Flash 2603",
      contextLimit: 262144,
    },
    {
      id: "step-3.5-flash",
      name: "Step 3.5 Flash",
      contextLimit: 262144,
    },
  ],
  "@ai-sdk/google": [
    {
      id: "gemini-2.5-flash-lite",
      name: "Gemini 2.5 Flash Lite",
      contextLimit: 1048576,
      outputLimit: 65536,
      modalities: {
        input: ["text", "image", "pdf", "video", "audio"],
        output: ["text"],
      },
      variants: {
        auto: {
          thinkingConfig: { includeThoughts: true, thinkingBudget: -1 },
        },
        "no-thinking": { thinkingConfig: { thinkingBudget: 0 } },
      },
    },
    {
      id: "gemini-3.8-flash",
      name: "Gemini 3.8 Flash",
      contextLimit: 1048576,
      outputLimit: 65536,
      modalities: { input: ["text", "image"], output: ["text"] },
      variants: {
        low: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "low" },
        },
        medium: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "medium" },
        },
        high: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "high" },
        },
      },
    },
    {
      id: "gemini-3.6-flash",
      name: "Gemini 3.6 Flash",
      contextLimit: 1048576,
      outputLimit: 65536,
      modalities: {
        input: ["text", "image", "pdf", "video", "audio"],
        output: ["text"],
      },
      variants: {
        minimal: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "minimal" },
        },
        low: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "low" },
        },
        medium: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "medium" },
        },
        high: {
          thinkingConfig: { includeThoughts: true, thinkingLevel: "high" },
        },
      },
    },
  ],
  "@ai-sdk/openai": [
    {
      id: "gpt-5.6-sol",
      name: "GPT-5.6 Sol",
      contextLimit: 272000,
      outputLimit: 128000,
      modalities: { input: ["text", "image"], output: ["text"] },
      variants: {
        low: {
          reasoningEffort: "low",
          reasoningSummary: "auto",
          textVerbosity: "medium",
        },
        medium: {
          reasoningEffort: "medium",
          reasoningSummary: "auto",
          textVerbosity: "medium",
        },
        high: {
          reasoningEffort: "high",
          reasoningSummary: "auto",
          textVerbosity: "medium",
        },
        xhigh: {
          reasoningEffort: "xhigh",
          reasoningSummary: "auto",
          textVerbosity: "medium",
        },
      },
    },
  ],
  "@ai-sdk/amazon-bedrock": [
    {
      id: "global.anthropic.claude-opus-5",
      name: "Claude Opus 5",
      contextLimit: 1000000,
      outputLimit: 128000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
    },
    {
      id: "global.anthropic.claude-sonnet-5",
      name: "Claude Sonnet 5",
      contextLimit: 1000000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
    },
    {
      id: "global.anthropic.claude-haiku-4-5-20251001-v1:0",
      name: "Claude Haiku 4.5",
      contextLimit: 200000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
    },
    {
      id: "us.amazon.nova-pro-v1:0",
      name: "Amazon Nova Pro",
      contextLimit: 300000,
      outputLimit: 5000,
      modalities: { input: ["text", "image"], output: ["text"] },
    },
    {
      id: "us.meta.llama4-maverick-17b-instruct-v1:0",
      name: "Meta Llama 4 Maverick",
      contextLimit: 131072,
      outputLimit: 131072,
      modalities: { input: ["text"], output: ["text"] },
    },
    {
      id: "us.deepseek.r1-v1:0",
      name: "DeepSeek R1",
      contextLimit: 131072,
      outputLimit: 131072,
      modalities: { input: ["text"], output: ["text"] },
    },
  ],
  "@ai-sdk/anthropic": [
    {
      id: "claude-sonnet-5-5",
      name: "Claude Sonnet 5.5",
      contextLimit: 1000000,
      outputLimit: 128000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { effort: "low" },
        medium: { effort: "medium" },
        high: { effort: "high" },
      },
    },
    {
      id: "claude-opus-5-5",
      name: "Claude Opus 5.5",
      contextLimit: 1000000,
      outputLimit: 128000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { effort: "low" },
        medium: { effort: "medium" },
        high: { effort: "high" },
        max: { effort: "max" },
      },
    },
    {
      id: "claude-haiku-5-5",
      name: "Claude Haiku 5.5",
      contextLimit: 1000000,
      outputLimit: 128000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
    },
    {
      id: "claude-opus-4-5-20251101",
      name: "Claude Opus 4.5",
      contextLimit: 200000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { thinking: { budgetTokens: 5000, type: "enabled" } },
        medium: { thinking: { budgetTokens: 13000, type: "enabled" } },
        high: { thinking: { budgetTokens: 18000, type: "enabled" } },
      },
    },
    {
      id: "claude-opus-5",
      name: "Claude Opus 5",
      contextLimit: 1000000,
      outputLimit: 128000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { effort: "low" },
        medium: { effort: "medium" },
        high: { effort: "high" },
        max: { effort: "max" },
      },
    },
    {
      id: "claude-haiku-4-5-20251001",
      name: "Claude Haiku 4.5",
      contextLimit: 200000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
    },
    {
      id: "gemini-claude-opus-4-5-thinking",
      name: "Antigravity - Claude Opus 4.5",
      contextLimit: 200000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { effort: "low" },
        medium: { effort: "medium" },
        high: { effort: "high" },
      },
    },
    {
      id: "gemini-claude-sonnet-4-5-thinking",
      name: "Antigravity - Claude Sonnet 4.5",
      contextLimit: 200000,
      outputLimit: 64000,
      modalities: { input: ["text", "image", "pdf"], output: ["text"] },
      variants: {
        low: { thinking: { budgetTokens: 5000, type: "enabled" } },
        medium: { thinking: { budgetTokens: 13000, type: "enabled" } },
        high: { thinking: { budgetTokens: 18000, type: "enabled" } },
      },
    },
  ],
};
const volcengineAgentPlanModels = (): OpenCodeProviderConfig["models"] => ({
  "ark-code-latest": {
    name: "Ark Code Latest",
  },
});
const zhipuGlmModels = (): OpenCodeProviderConfig["models"] => ({
  "glm-5.3": { name: "GLM-5.3", reasoning: true },
  "glm-5.3-flash": {
    name: "GLM-5.3-Flash",
    reasoning: true,
    limit: { context: 1048576, output: 131072 },
    modalities: { input: ["text", "image"], output: ["text"] },
  },
});
const qwenAiPlatformModels = (): OpenCodeProviderConfig["models"] => ({
  "qwen3.8-max": {
    name: "Qwen3.8 Max",
    reasoning: true,
    limit: { context: 983616, output: 131072 },
    modalities: { input: ["text", "image", "video"], output: ["text"] },
  },
  "qwen3.8-flash": {
    name: "Qwen3.8 Flash",
    reasoning: true,
    limit: { context: 983616, output: 131072 },
    modalities: { input: ["text", "image", "video"], output: ["text"] },
  },
});
const qwenCloudModels = (): OpenCodeProviderConfig["models"] => ({
  "qwen3.8-max": {
    name: "Qwen3.8 Max",
    reasoning: true,
    limit: { context: 983616, output: 131072 },
    modalities: { input: ["text", "image", "video"], output: ["text"] },
  },
  "qwen3.8-flash": {
    name: "Qwen3.8 Flash",
    reasoning: true,
    limit: { context: 983616, output: 131072 },
    modalities: { input: ["text", "image", "video"], output: ["text"] },
  },
  "qwen3.7-max": { name: "Qwen3.7 Max", reasoning: true },
});
const stepFunModels = (): OpenCodeProviderConfig["models"] => ({
  "step-3.5-flash-2603": { name: "Step 3.5 Flash 2603", reasoning: true },
  "step-3.5-flash": { name: "Step 3.5 Flash", reasoning: true },
  "step-3.7-flash": {
    name: "Step 3.7 Flash",
    reasoning: true,
    limit: { context: 256000, output: 256000 },
    modalities: { input: ["text", "image"], output: ["text"] },
  },
  "step-5-preview": {
    name: "Step 5 Preview",
    reasoning: true,
    limit: { context: 1000000, output: 64000 },
    modalities: { input: ["text", "image"], output: ["text"] },
  },
});
const miniMaxModels = (): OpenCodeProviderConfig["models"] => ({
  "MiniMax-M4": {
    name: "MiniMax M4",
    reasoning: true,
    limit: { context: 1000000, output: 131072 },
    modalities: { input: ["text", "image"], output: ["text"] },
    variants: MINIMAX_M31_VARIANTS,
  },
  "MiniMax-M3.1-Flash": {
    name: "MiniMax M3.1 Flash",
    reasoning: true,
    limit: { context: 1000000, output: 131072 },
    modalities: { input: ["text", "image"], output: ["text"] },
    variants: MINIMAX_M31_VARIANTS,
  },
});

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function normalizeAiSdkPackage(value: string): string {
  return value.startsWith("@ai-sdk/") ? `aisdk:${value}` : value;
}

function normalizePresetModel(model: OpenCodeProviderConfig["models"][string]) {
  const { reasoning, modalities, variants, ...rest } =
    model as OpenCodeProviderConfig["models"][string] & {
      reasoning?: boolean;
      modalities?: { input?: string[]; output?: string[] };
      variants?: Record<string, unknown> | Array<Record<string, unknown>>;
    };
  const capabilities: Record<string, unknown> = isRecord(model.capabilities)
    ? { ...model.capabilities }
    : {};
  if (modalities) {
    if (modalities.input && capabilities.input === undefined) {
      capabilities.input = modalities.input;
    }
    if (modalities.output && capabilities.output === undefined) {
      capabilities.output = modalities.output;
    }
    if (capabilities.tools === undefined) capabilities.tools = true;
  }
  if (reasoning === true || reasoning === false) {
    const current = isRecord(capabilities.reasoning)
      ? capabilities.reasoning
      : {};
    capabilities.reasoning = { ...current, supported: reasoning };
  }
  let normalizedVariants = variants;
  if (isRecord(variants)) {
    normalizedVariants = Object.entries(variants).map(([id, settings]) => ({
      id,
      ...(isRecord(settings) ? settings : {}),
    }));
  }
  return {
    ...rest,
    ...(Object.keys(capabilities).length > 0 ? { capabilities } : {}),
    ...(normalizedVariants === undefined
      ? {}
      : { variants: normalizedVariants }),
  } as OpenCodeProviderConfig["models"][string];
}

function normalizePreset(preset: OpenCodeProviderPreset & PresetIdentity) {
  return {
    ...preset,
    settingsConfig: {
      ...preset.settingsConfig,
      package: normalizeAiSdkPackage(preset.settingsConfig.package),
      models: Object.fromEntries(
        Object.entries(preset.settingsConfig.models).map(([id, model]) => [
          id,
          normalizePresetModel(model),
        ]),
      ),
    },
  };
}

export const opencodeProviderPresets: (OpenCodeProviderPreset &
  PresetIdentity)[] = [
  {
    id: "opencode-火山-agent-plan",
    name: "火山 Agent Plan",
    family: "volcengine",
    planKey: "agentPlan",
    websiteUrl: "https://www.volcengine.com/activity/agentplan",
    apiKeyUrl: "https://www.volcengine.com/activity/agentplan",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "火山 Agent Plan",
      settings: {
        baseURL: "https://ark.cn-beijing.volces.com/api/plan/v3",
        apiKey: "",
        setCacheKey: true,
      },
      models: volcengineAgentPlanModels(),
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-火山-coding-plan",
    name: "火山 Coding Plan",
    family: "volcengine",
    planKey: "codingPlan",
    websiteUrl: "https://www.volcengine.com/activity/codingplan",
    apiKeyUrl: "https://www.volcengine.com/activity/codingplan",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "火山 Coding Plan",
      settings: {
        baseURL: "https://ark.cn-beijing.volces.com/api/coding/v3",
        apiKey: "",
        setCacheKey: true,
      },
      models: volcengineAgentPlanModels(),
    },
    category: "cn_official",
    icon: "huoshan",
    iconColor: "#3370FF",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-volcengine-doubao",
    name: "Volcengine Doubao",
    family: "volcengine",
    planKey: "payg",
    nameKey: "providerForm.presets.doubaoseed",
    websiteUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    apiKeyUrl:
      "https://console.volcengine.com/ark/region:ark+cn-beijing/apiKey?apikey=%7B%7D",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Volcengine Doubao",
      settings: {
        baseURL: "https://ark.cn-beijing.volces.com/api/v3",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "doubao-seed-2-1-pro-260915": {
          name: "Doubao Seed 2.1 Pro",
          reasoning: true,
        },
      },
    },
    category: "cn_official",
    icon: "doubao",
    iconColor: "#3370FF",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-openai-api",
    // OpenAI 平台 API Key 直连 Responses（按量计费）
    name: "OpenAI API",
    websiteUrl: "https://platform.openai.com",
    apiKeyUrl: "https://platform.openai.com/api-keys",
    settingsConfig: {
      package: "@ai-sdk/openai",
      name: "OpenAI API",
      settings: {
        baseURL: "https://api.openai.com/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "gpt-6.1-sol": { name: "GPT-6.1 Sol", reasoning: true },
        "gpt-6-luna": { name: "GPT-6 Luna", reasoning: true },
      },
    },
    category: "cn_official",
    icon: "openai",
    iconColor: "#00A67E",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-deepseek",
    name: "DeepSeek",
    websiteUrl: "https://platform.deepseek.com",
    apiKeyUrl: "https://platform.deepseek.com/api_keys",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      settings: {
        baseURL: "https://api.deepseek.com/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "deepseek-flash": {
          name: "DeepSeek V4.1 Flash",
          reasoning: true,
          limit: { context: 1000000, output: 384000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "cn_official",
    icon: "deepseek",
    iconColor: "#1E88E5",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-zhipu-glm",
    name: "Zhipu GLM",
    family: "zhipu",
    regionKey: "cn",
    websiteUrl: "https://open.bigmodel.cn",
    apiKeyUrl: "https://www.bigmodel.cn/claude-code",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Zhipu GLM",
      settings: {
        baseURL: "https://open.bigmodel.cn/api/coding/paas/v4",
        apiKey: "",
        setCacheKey: true,
      },
      models: zhipuGlmModels(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder: "https://open.bigmodel.cn/api/coding/paas/v4",
        defaultValue: "https://open.bigmodel.cn/api/coding/paas/v4",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-zhipu-glm-en",
    name: "Zhipu GLM en",
    family: "zhipu",
    regionKey: "intl",
    websiteUrl: "https://z.ai",
    apiKeyUrl: "https://z.ai/subscribe",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Zhipu GLM en",
      settings: {
        baseURL: "https://api.z.ai/api/coding/paas/v4",
        apiKey: "",
        setCacheKey: true,
      },
      models: zhipuGlmModels(),
    },
    category: "cn_official",
    icon: "zhipu",
    iconColor: "#0F62FE",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder: "https://api.z.ai/api/coding/paas/v4",
        defaultValue: "https://api.z.ai/api/coding/paas/v4",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-千问ai平台",
    name: "千问AI平台",
    family: "qianwen",
    planKey: "payg",
    websiteUrl: "https://platform.qianwenai.com/",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "千问AI平台",
      settings: {
        baseURL: "https://maas.qianwenaiapi.com/compatible-mode/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: qwenAiPlatformModels(),
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder: "https://maas.qianwenaiapi.com/compatible-mode/v1",
        defaultValue: "https://maas.qianwenaiapi.com/compatible-mode/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-千问ai平台-token-plan",
    name: "千问AI平台 Token Plan",
    family: "qianwen",
    planKey: "tokenPlan",
    websiteUrl: "https://platform.qianwenai.com/pricing/token-plan",
    apiKeyUrl: "https://platform.qianwenai.com/home/api-keys",
    settingsConfig: {
      package: "@ai-sdk/anthropic",
      name: "千问AI平台 Token Plan",
      settings: {
        baseURL: "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: qwenAiPlatformModels(),
    },
    category: "cn_official",
    icon: "qianwenai",
    iconColor: "#624AFF",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder:
          "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/v1",
        defaultValue:
          "https://token-plan.maas.qianwenaiapi.com/apps/anthropic/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-qwencloud",
    name: "QwenCloud",
    family: "qwencloud",
    planKey: "payg",
    websiteUrl: "https://home.qwencloud.com/",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "QwenCloud",
      settings: {
        baseURL:
          "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: qwenCloudModels(),
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder:
          "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
        defaultValue:
          "https://ap-southeast-1.maas.qwencloudapi.com/compatible-mode/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-qwencloud-for-coding",
    name: "QwenCloud For Coding",
    family: "qwencloud",
    planKey: "coding",
    websiteUrl: "https://www.qwencloud.com",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      package: "@ai-sdk/anthropic",
      name: "QwenCloud For Coding",
      settings: {
        baseURL: "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "qwen3.7-plus": { name: "Qwen3.7 Plus", reasoning: true },
        "qwen3.6-plus": { name: "Qwen3.6 Plus", reasoning: true },
        "qwen3-coder-plus": { name: "Qwen3 Coder Plus" },
      },
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder:
          "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic/v1",
        defaultValue:
          "https://coding-intl.dashscope.aliyuncs.com/apps/anthropic/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-qwencloud-token-plan",
    name: "QwenCloud Token Plan",
    family: "qwencloud",
    planKey: "tokenPlan",
    websiteUrl: "https://www.qwencloud.com/pricing/token-plan",
    apiKeyUrl: "https://home.qwencloud.com/api-keys",
    settingsConfig: {
      package: "@ai-sdk/anthropic",
      name: "QwenCloud Token Plan",
      settings: {
        baseURL: "https://token-plan.maas.qwencloudapi.com/apps/anthropic/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: qwenCloudModels(),
    },
    category: "cn_official",
    icon: "qwencloud",
    iconColor: "#6336E7",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder:
          "https://token-plan.maas.qwencloudapi.com/apps/anthropic/v1",
        defaultValue:
          "https://token-plan.maas.qwencloudapi.com/apps/anthropic/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-stepfun",
    name: "StepFun",
    family: "stepfun",
    regionKey: "cn",
    websiteUrl: "https://platform.stepfun.com/step-plan",
    apiKeyUrl: "https://platform.stepfun.com/interface-key",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "StepFun",
      settings: {
        baseURL: "https://api.stepfun.com/step_plan/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: stepFunModels(),
    },
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder: "https://api.stepfun.com/step_plan/v1",
        defaultValue: "https://api.stepfun.com/step_plan/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "step-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-stepfun-en",
    name: "StepFun en",
    family: "stepfun",
    regionKey: "intl",
    websiteUrl: "https://platform.stepfun.ai/step-plan",
    apiKeyUrl: "https://platform.stepfun.ai/interface-key",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "StepFun en",
      settings: {
        baseURL: "https://api.stepfun.ai/step_plan/v1",
        apiKey: "",
      },
      models: stepFunModels(),
    },
    category: "cn_official",
    icon: "stepfun",
    iconColor: "#16D6D2",
    templateValues: {
      baseURL: {
        label: "Base URL",
        placeholder: "https://api.stepfun.ai/step_plan/v1",
        defaultValue: "https://api.stepfun.ai/step_plan/v1",
        editorValue: "",
      },
      apiKey: {
        label: "API Key",
        placeholder: "step-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-minimax",
    name: "MiniMax",
    family: "minimax",
    regionKey: "cn",
    websiteUrl: "https://platform.minimax.cn",
    apiKeyUrl: "https://platform.minimax.cn/subscribe/token-plan",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "MiniMax",
      settings: {
        baseURL: "https://api.minimax.cn/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: miniMaxModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-minimax-en",
    name: "MiniMax en",
    family: "minimax",
    regionKey: "intl",
    websiteUrl: "https://platform.minimax.io",
    apiKeyUrl: "https://platform.minimax.io/subscribe/coding-plan",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "MiniMax en",
      settings: {
        baseURL: "https://api.minimax.io/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: miniMaxModels(),
    },
    category: "cn_official",
    theme: {
      backgroundColor: "#f64551",
      textColor: "#FFFFFF",
    },
    icon: "minimax",
    iconColor: "#FF6B6B",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-xiaomi-mimo",
    name: "Xiaomi MiMo",
    family: "xiaomi-mimo",
    planKey: "payg",
    websiteUrl: "https://platform.xiaomimimo.com",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/api-keys",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Xiaomi MiMo",
      settings: {
        baseURL: "https://api.xiaomimimo.com/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "mimo-v2.6-flash": {
          name: "MiMo V2.6 Flash",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "mimo-v2.6-pro-ultraspeed": {
          name: "MiMo V2.6 Pro UltraSpeed",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-xiaomi-mimo-token-plan-china",
    name: "Xiaomi MiMo Token Plan (China)",
    family: "xiaomi-mimo",
    planKey: "tokenPlan",
    websiteUrl: "https://platform.xiaomimimo.com/#/token-plan",
    apiKeyUrl: "https://platform.xiaomimimo.com/#/console/plan-manage",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Xiaomi MiMo Token Plan (China)",
      settings: {
        baseURL: "https://token-plan-cn.xiaomimimo.com/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "mimo-v2.6-pro": {
          name: "MiMo V2.6 Pro",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "mimo-v2.6-flash": {
          name: "MiMo V2.6 Flash",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "cn_official",
    icon: "xiaomimimo",
    iconColor: "#000000",
    templateValues: {
      apiKey: {
        label: "Token Plan API Key",
        placeholder: "tp-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-opencode-go",
    name: "OpenCode Go",
    websiteUrl: "https://opencode.ai/go",
    apiKeyUrl: "https://opencode.ai/go",
    partnerPromotionKey: "opencode_go",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "OpenCode Go",
      settings: {
        baseURL: "https://opencode.ai/zen/go/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "glm-5.3": { name: "GLM 5.3", reasoning: true },
        "glm-5.3-flash": { name: "GLM 5.3 Flash", reasoning: true },
        "kimi-k3.1-pro": { name: "Kimi K3.1 Pro", reasoning: true },
        // OpenCode Go 的 DeepSeek V4.1 Flash 只收 low / high / max（models.dev
        // opencode-go 的 reasoning_options）；OpenCode 给 openai-compatible 默认生成
        // low / medium / high，故禁用 medium、补上 max
        "deepseek-v4.1-flash": {
          name: "DeepSeek V4.1 Flash",
          reasoning: true,
          variants: {
            low: { reasoningEffort: "low" },
            medium: { disabled: true },
            high: { reasoningEffort: "high" },
            max: { reasoningEffort: "max" },
          },
        },
        "mimo-v2.6-pro": { name: "MiMo V2.6 Pro", reasoning: true },
      },
    },
    category: "third_party",
    icon: "opencode",
    iconColor: "#211E1E",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-siliconflow",
    name: "SiliconFlow",
    family: "siliconflow",
    regionKey: "cn",
    websiteUrl: "https://siliconflow.cn",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "SiliconFlow",
      settings: {
        baseURL: "https://api.siliconflow.cn/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "deepseek-ai/DeepSeek-V4-Flash": {
          name: "DeepSeek V4 Flash",
          reasoning: true,
          limit: { context: 1048576, output: 384000 },
        },
      },
    },
    category: "aggregator",
    icon: "siliconflow",
    iconColor: "#6E29F6",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-siliconflow-en",
    name: "SiliconFlow en",
    family: "siliconflow",
    regionKey: "intl",
    websiteUrl: "https://siliconflow.com",
    apiKeyUrl: "https://cloud.siliconflow.cn/i/YflgU2Ve",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "SiliconFlow en",
      settings: {
        baseURL: "https://api.siliconflow.com/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "moonshotai/Kimi-K3": {
          name: "Kimi K3",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "zai-org/GLM-5.3": {
          name: "GLM-5.3",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text"], output: ["text"] },
        },
        "zai-org/GLM-5.3-Flash": {
          name: "GLM-5.3 Flash",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "MiniMaxAI/MiniMax-M3": {
          name: "MiniMax M3",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "deepseek-ai/DeepSeek-V4.1-Flash": {
          name: "DeepSeek V4.1 Flash",
          reasoning: true,
          limit: { context: 1048576, output: 384000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "aggregator",
    icon: "siliconflow",
    iconColor: "#000000",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-openrouter",
    name: "OpenRouter",
    websiteUrl: "https://openrouter.ai",
    apiKeyUrl: "https://openrouter.ai/keys",
    settingsConfig: {
      package: "@ai-sdk/anthropic",
      name: "OpenRouter",
      settings: {
        baseURL: "https://openrouter.ai/api/v1",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "anthropic/claude-sonnet-5.5": {
          name: "Claude Sonnet 5.5",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "anthropic/claude-haiku-5.5": {
          name: "Claude Haiku 5.5",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "anthropic/claude-opus-5.5": {
          name: "Claude Opus 5.5",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "anthropic/claude-fable-5.1": {
          name: "Claude Fable 5.1",
          reasoning: true,
          limit: { context: 1000000, output: 128000 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "aggregator",
    icon: "openrouter",
    iconColor: "#6566F1",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "sk-or-...",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-novita-ai",
    name: "Novita AI",
    websiteUrl: "https://novita.ai",
    apiKeyUrl: "https://novita.ai",
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Novita AI",
      settings: {
        baseURL: "https://api.novita.ai/openai",
        apiKey: "",
        setCacheKey: true,
      },
      models: {
        "zai-org/glm-5.3": {
          name: "GLM-5.3",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text"], output: ["text"] },
        },
        "zai-org/glm-5.3-flash": {
          name: "GLM-5.3-Flash",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "moonshotai/kimi-k3.1-pro": {
          name: "Kimi K3.1 Pro",
          reasoning: true,
          limit: { context: 1048576, output: 131072 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "aggregator",
    icon: "novita",
    iconColor: "#000000",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-aws-bedrock",
    name: "AWS Bedrock",
    websiteUrl: "https://aws.amazon.com/bedrock/",
    settingsConfig: {
      package: "@ai-sdk/amazon-bedrock",
      name: "AWS Bedrock",
      settings: {
        region: "${region}",
        accessKeyId: "${accessKeyId}",
        secretAccessKey: "${secretAccessKey}",
        setCacheKey: true,
      },
      models: {
        "global.anthropic.claude-opus-5": {
          name: "Claude Opus 5",
          reasoning: true,
        },
        "global.anthropic.claude-sonnet-5": {
          name: "Claude Sonnet 5",
          reasoning: true,
        },
        "global.anthropic.claude-haiku-4-5-20251001-v1:0": {
          name: "Claude Haiku 4.5",
          reasoning: true,
        },
        "us.amazon.nova-pro-v1:0": { name: "Amazon Nova Pro" },
        "us.meta.llama4-maverick-17b-instruct-v1:0": {
          name: "Meta Llama 4 Maverick",
        },
        "us.deepseek.r1-v1:0": { name: "DeepSeek R1", reasoning: true },
      },
    },
    category: "cloud_provider",
    icon: "aws",
    iconColor: "#FF9900",
    templateValues: {
      region: {
        label: "AWS Region",
        placeholder: "us-west-2",
        defaultValue: "us-west-2",
        editorValue: "us-west-2",
      },
      accessKeyId: {
        label: "Access Key ID",
        placeholder: "AKIA...",
        editorValue: "",
      },
      secretAccessKey: {
        label: "Secret Access Key",
        placeholder: "your-secret-key",
        editorValue: "",
      },
    },
  },
  {
    id: "opencode-ollama",
    name: "Ollama",
    websiteUrl: "https://ollama.com",
    // 本机 OpenAI 兼容端点（docs.ollama.com/integrations/opencode、
    // opencode.ai/docs/providers，2026-10-14 核对）；models.dev 只有
    // ollama-cloud 没有本机 ollama，OpenCode 文档也要求手动配置，不算内置。
    // 服务端不校验 Key，填占位值 ollama。OpenCode 要求窗口至少 64k，工具调用
    // 不灵时先调大服务端窗口（OLLAMA_CONTEXT_LENGTH）。模型换成自己已下载的；
    // qwen3.5 的 output 取 Qwen 官方建议值，gpt-oss 沿用 Pi 目录口径
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "Ollama",
      settings: {
        baseURL: "http://localhost:11434/v1",
        apiKey: "ollama",
        setCacheKey: true,
      },
      models: {
        "qwen3.5": {
          name: "Qwen3.5",
          reasoning: true,
          limit: { context: 262144, output: 32768 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
        "gpt-oss:20b": {
          name: "GPT-OSS 20B",
          reasoning: true,
          limit: { context: 131072, output: 65536 },
          modalities: { input: ["text"], output: ["text"] },
        },
      },
    },
    category: "local",
    icon: "ollama",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "ollama",
        editorValue: "ollama",
      },
    },
  },
  {
    id: "opencode-llama-cpp",
    name: "llama.cpp",
    websiteUrl: "https://github.com/ggml-org/llama.cpp",
    // 本机 llama-server 的 OpenAI Chat 端点（github.com/ggml-org/llama.cpp/blob/
    // master/tools/server/README.md、opencode.ai/docs/providers，2026-10-14
    // 核对）；models.dev 没有 llama.cpp，OpenCode 文档也要求手动配置，不算内置。
    // 默认端口 b11521（PR #30159）起为 9931，v0.6.0 及更早、Homebrew 与 Docker
    // 仍是 8080；只监听 IPv4 的 127.0.0.1。不带 --api-key 时不校验，填占位值
    // no-key（同 README 示例）。默认模型取 ggml-org 官方 GGUF 的 Qwen3-Coder
    // 30B A3B（原生窗口 262144、建议输出 65536，取 Qwen 模型卡），换成自己已
    // 下载的；本地实际窗口受 -c / --fit / -np 限制，更小时把 context 一起调小
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "llama.cpp",
      settings: {
        baseURL: "http://127.0.0.1:9931/v1",
        apiKey: "no-key",
        setCacheKey: true,
      },
      models: {
        "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF": {
          name: "Qwen3-Coder 30B A3B",
          limit: { context: 262144, output: 65536 },
          modalities: { input: ["text"], output: ["text"] },
        },
      },
    },
    category: "local",
    icon: "llamacpp",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "no-key",
        editorValue: "no-key",
      },
    },
  },
  {
    id: "opencode-vllm",
    name: "vLLM",
    websiteUrl: "https://vllm.ai",
    // 本机 vllm serve 的 OpenAI Chat 端点（docs.vllm.ai/en/latest/serving/
    // online_serving/openai_compatible_server、opencode.ai/docs/providers，
    // 2026-10-14 核对）；models.dev 没有 vllm，OpenCode 文档也没有 vLLM 段落，
    // 不算内置。默认端口 8000，不带 --host 时监听全部 IPv4 网卡，建议加
    // --host 127.0.0.1；工具调用要启动时加 --enable-auto-tool-choice
    // --tool-call-parser qwen3_coder，思考另加 --reasoning-parser qwen3。不带
    // --api-key 时不校验，填官方占位值 dummy（带了就填那个值，只认 Bearer）。
    // 默认模型取 vLLM Codex 接入页的示例 Qwen/Qwen3.6-27B（原生窗口 262144、
    // 建议输出 32768，取 Qwen 模型卡），须与 /v1/models 的 id 一致，换成自己
    // 已下载的；本地实际窗口受 --max-model-len 限制，更小时把 context 一起调小
    settingsConfig: {
      package: "@ai-sdk/openai-compatible",
      name: "vLLM",
      settings: {
        baseURL: "http://localhost:8000/v1",
        apiKey: "dummy",
        setCacheKey: true,
      },
      models: {
        "Qwen/Qwen3.6-27B": {
          name: "Qwen3.6 27B",
          reasoning: true,
          limit: { context: 262144, output: 32768 },
          modalities: { input: ["text", "image"], output: ["text"] },
        },
      },
    },
    category: "local",
    icon: "vllm",
    templateValues: {
      apiKey: {
        label: "API Key",
        placeholder: "dummy",
        editorValue: "dummy",
      },
    },
  },
  {
    id: "opencode-oh-my-opencode",
    name: "Oh My OpenCode",
    websiteUrl: "https://github.com/code-yeongyu/oh-my-openagent",
    settingsConfig: {
      package: "",
      settings: {},
      models: {},
    },
    category: "omo" as ProviderCategory,
    icon: "opencode",
    iconColor: "#8B5CF6",
    isCustomTemplate: true,
  },
  {
    id: "opencode-oh-my-opencode-slim",
    name: "Oh My OpenCode Slim",
    websiteUrl: "https://github.com/alvinunreal/oh-my-opencode-slim",
    settingsConfig: {
      package: "",
      settings: {},
      models: {},
    },
    category: "omo-slim" as ProviderCategory,
    icon: "opencode",
    iconColor: "#6366F1",
    isCustomTemplate: true,
  },
].map((preset) =>
  normalizePreset(preset as OpenCodeProviderPreset & PresetIdentity),
);
