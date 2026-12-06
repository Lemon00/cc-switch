// Icon metadata for search and categorization
import { IconMetadata } from "@/types/icon";
export const iconMetadata: Record<string, IconMetadata> = {
  anthropic: {
    name: "anthropic",
    displayName: "Anthropic",
    category: "ai-provider",
    keywords: ["claude"],
    defaultColor: "#D4915D",
  },
  aws: {
    name: "aws",
    displayName: "AWS",
    category: "cloud",
    keywords: ["amazon", "cloud"],
    defaultColor: "#FF9900",
  },
  azure: {
    name: "azure",
    displayName: "Azure",
    category: "cloud",
    keywords: ["microsoft", "cloud"],
    defaultColor: "#0078D4",
  },
  huoshan: {
    name: "huoshan",
    displayName: "火山方舟",
    category: "ai-provider",
    keywords: ["huoshan", "volcengine", "ark", "agentplan", "byteplus"],
    defaultColor: "#3370FF",
  },
  claude: {
    name: "claude",
    displayName: "Claude",
    category: "ai-provider",
    keywords: ["anthropic"],
    defaultColor: "#D4915D",
  },
  cloudflare: {
    name: "cloudflare",
    displayName: "Cloudflare",
    category: "cloud",
    keywords: ["cloudflare", "cdn"],
    defaultColor: "#F38020",
  },
  commandcode: {
    name: "commandcode",
    displayName: "Command Code",
    category: "ai-provider",
    shape: "tile",
    keywords: [
      "commandcode",
      "command code",
      "aggregator",
      "relay",
      "gateway",
      "claude",
      "codex",
    ],
    defaultColor: "#000000",
  },
  deepseek: {
    name: "deepseek",
    displayName: "DeepSeek",
    category: "ai-provider",
    keywords: ["deep", "seek"],
    defaultColor: "#1E88E5",
  },
  doubao: {
    name: "doubao",
    displayName: "doubao",
    category: "other",
    keywords: [],
    defaultColor: "currentColor",
  },
  gemini: {
    name: "gemini",
    displayName: "Gemini",
    category: "ai-provider",
    keywords: ["google"],
    defaultColor: "#4285F4",
  },
  github: {
    name: "github",
    displayName: "GitHub",
    category: "tool",
    keywords: ["git", "version control"],
    defaultColor: "#181717",
  },
  google: {
    name: "google",
    displayName: "Google",
    category: "ai-provider",
    keywords: ["gemini", "bard"],
    defaultColor: "#4285F4",
  },
  minimax: {
    name: "minimax",
    displayName: "MiniMax",
    category: "ai-provider",
    keywords: ["minimax"],
    defaultColor: "#FF6B6B",
  },
  zenmux: {
    name: "zenmux",
    displayName: "ZenMux",
    category: "ai-provider",
    shape: "tile",
    keywords: ["zenmux", "zen", "mux"],
    defaultColor: "#6366F1",
  },
  mistral: {
    name: "mistral",
    displayName: "Mistral",
    category: "ai-provider",
    keywords: ["mistral"],
    defaultColor: "#FF7000",
  },
  newapi: {
    name: "newapi",
    displayName: "newapi",
    category: "other",
    keywords: [],
    defaultColor: "currentColor",
  },
  ollama: {
    name: "ollama",
    displayName: "ollama",
    category: "other",
    keywords: [],
    defaultColor: "currentColor",
  },
  openai: {
    name: "openai",
    displayName: "OpenAI",
    category: "ai-provider",
    keywords: ["gpt", "chatgpt"],
    defaultColor: "currentColor",
  },
  antigravity: {
    name: "antigravity",
    displayName: "Antigravity",
    category: "ai-provider",
    keywords: ["antigravity", "agy", "google"],
    defaultColor: "#3186FF",
  },
  qianwenai: {
    name: "qianwenai",
    displayName: "千问AI平台",
    category: "ai-provider",
    keywords: ["qianwenai", "qianwen", "qwen", "aliyun", "alibaba"],
    defaultColor: "#624AFF",
  },
  qwen: {
    name: "qwen",
    displayName: "qwen",
    category: "other",
    keywords: [],
    defaultColor: "currentColor",
  },
  qwencloud: {
    name: "qwencloud",
    displayName: "QwenCloud",
    category: "ai-provider",
    keywords: ["qwencloud", "qwen", "aliyun", "alibaba"],
    defaultColor: "#6336E7",
  },
  zhipu: {
    name: "zhipu",
    displayName: "Zhipu AI",
    category: "ai-provider",
    keywords: ["chatglm", "glm"],
    defaultColor: "#0F62FE",
  },
  openrouter: {
    name: "openrouter",
    displayName: "OpenRouter",
    category: "ai-provider",
    keywords: ["openrouter", "router", "aggregator"],
    defaultColor: "#6566F1",
  },
  sub2api: {
    name: "sub2api",
    displayName: "Sub2API",
    category: "ai-provider",
    shape: "tile",
    keywords: [
      "sub2api",
      "sub2",
      "aggregator",
      "relay",
      "gateway",
      "claude",
      "codex",
      "gemini",
    ],
    defaultColor: "#39D9E7",
  },
  xiaomimimo: {
    name: "xiaomimimo",
    displayName: "Xiaomi MiMo",
    category: "ai-provider",
    shape: "tile",
    keywords: ["xiaomimimo", "xiaomi", "mimo"],
    defaultColor: "#000000",
  },
  novita: {
    name: "novita",
    displayName: "Novita AI",
    category: "ai-provider",
    keywords: ["novita", "novita ai"],
    defaultColor: "#000000",
  },
  stepfun: {
    name: "stepfun",
    displayName: "StepFun",
    category: "ai-provider",
    keywords: ["stepfun", "step", "jieyue", "阶跃星辰"],
    defaultColor: "#005AFF",
  },
  lmstudio: {
    name: "lmstudio",
    displayName: "LM Studio",
    category: "tool",
    keywords: ["lmstudio", "lm studio", "local", "inference"],
    defaultColor: "currentColor",
  },
  llamacpp: {
    name: "llamacpp",
    displayName: "llama.cpp",
    category: "tool",
    keywords: [
      "llamacpp",
      "llama.cpp",
      "llama-server",
      "ggml",
      "local",
      "inference",
    ],
    defaultColor: "currentColor",
  },
  vllm: {
    name: "vllm",
    displayName: "vLLM",
    category: "tool",
    keywords: ["vllm", "local", "inference"],
    defaultColor: "currentColor",
  },
  opencode: {
    name: "opencode",
    displayName: "OpenCode",
    category: "ai-provider",
    keywords: ["opencode", "zen", "go", "coding"],
    defaultColor: "#211E1E",
  },
  siliconflow: {
    name: "siliconflow",
    displayName: "SiliconFlow",
    category: "ai-provider",
    keywords: ["siliconflow", "硅基流动", "aggregator"],
    defaultColor: "#6E29F6",
  },
  mcp: {
    name: "mcp",
    displayName: "MCP",
    category: "tool",
    keywords: ["mcp", "model context protocol", "tool"],
    defaultColor: "currentColor",
  },
};
export function getIconMetadata(name: string): IconMetadata | undefined {
  return iconMetadata[name.toLowerCase()];
}
export function isTileIcon(name?: string): boolean {
  return !!name && getIconMetadata(name)?.shape === "tile";
}
export function searchIcons(query: string): string[] {
  const lowerQuery = query.toLowerCase();
  return Object.values(iconMetadata)
    .filter(
      (meta) =>
        meta.name.includes(lowerQuery) ||
        meta.displayName.toLowerCase().includes(lowerQuery) ||
        meta.keywords.some((k) => k.includes(lowerQuery)),
    )
    .map((meta) => meta.name);
}
