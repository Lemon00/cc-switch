import { describe, expect, it } from "vitest";
import { codexProviderPresets } from "@/config/codexProviderPresets";
// 预填口径（2026-08-15 官方文档盘点 + Jason 同日拍板"表单可见性优先"）：
// - native Responses 直连预设：填厂商官方声明的真实差异化档位子集（含照抄
//   DeepSeek 官方 catalog 镜像、MiniMax/MiMo 与模板默认相同的显式声明——
//   表单显示"未设置"的误导比快照过时/冗余声明的代价更大）；
// - Chat 路由预设（supportsEffort:false）：档位值不进 wire，仅当预设声明了
//   真实思考开关（supportsThinking + thinkingParam）时填两态 none/high；
//   未确认开关且模型会思考时，仅列 high 表示单一思考模式；
// - 后端对两条路径的 catalog 都应用 per-row 覆盖（apply_codex_reasoning_
//   level_override "Applies to every profile"）。
// 后端 codex_canonical_efforts 对未知值静默丢弃——预设里的拼写错误不会报错，
// 只会让 Codex 选择器静默少档/错档，所以白名单校验必须在测试层兜住。
const CANONICAL_EFFORTS = [
  "none",
  "minimal",
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
  "ultra",
];
function catalogModel(presetName: string, modelId: string) {
  const preset = codexProviderPresets.find((item) => item.name === presetName);
  expect(preset, `preset ${presetName}`).toBeDefined();
  const model = (preset?.modelCatalog ?? []).find(
    (item) => item.model === modelId,
  );
  expect(model, `${presetName} catalog model ${modelId}`).toBeDefined();
  return model!;
}
describe("Codex preset pre-filled reasoning levels", () => {
  // 每条期望值都对应官方文档证据（见预设文件内注释）；改动任一侧前先核对来源。
  // 第四位=期望的显式 defaultReasoningLevel：用于官方 catalog 的默认值，
  // 或让 Chat catalog 与预设 config.toml 的显式 high 一致（否则可能回落 max）。
  const EXPECTED: Array<[string, string, string[], string?]> = [
    // 火山官方 Codex 接入文档四份一致：low/medium/high
    ["火山 Agent Plan", "ark-code-latest", ["low", "medium", "high"]],
    ["火山 Coding Plan", "ark-code-latest", ["low", "medium", "high"]],
    // 方舟深度思考文档：本模型无限制的通用四档（minimal=关思考直接回答）
    [
      "Volcengine Doubao",
      "doubao-seed-2-1-pro-260915",
      ["minimal", "low", "medium", "high"],
    ],
    // DeepSeek 直连照抄官方 catalog 镜像
    ["DeepSeek", "deepseek-flash", ["low", "high", "max"]],
    // 官方 MiniMax 现只有 M4 和 M3.1-Flash，思考不可关，effort 为 low–max
    [
      "MiniMax",
      "MiniMax-M3.1-Flash",
      ["low", "medium", "high", "xhigh", "max"],
    ],
    ["MiniMax", "MiniMax-M4", ["low", "medium", "high", "xhigh", "max"], "max"],
    [
      "MiniMax en",
      "MiniMax-M3.1-Flash",
      ["low", "medium", "high", "xhigh", "max"],
    ],
    [
      "MiniMax en",
      "MiniMax-M4",
      ["low", "medium", "high", "xhigh", "max"],
      "max",
    ],
    ["Xiaomi MiMo", "mimo-v2.6-pro", ["none", "low", "medium", "high"], "low"],
    [
      "Xiaomi MiMo",
      "mimo-v2.6-flash",
      ["none", "low", "medium", "high"],
      "low",
    ],
    [
      "Xiaomi MiMo Token Plan (China)",
      "mimo-v2.6-pro",
      ["none", "low", "medium", "high"],
      "low",
    ],
    [
      "Xiaomi MiMo Token Plan (China)",
      "mimo-v2.6-flash",
      ["none", "low", "medium", "high"],
      "low",
    ],
    // 智谱官方 Codex 接入页自带 models.json
    ["Zhipu GLM", "glm-5.3", ["low", "high", "max"], "max"],
    ["Zhipu GLM", "glm-5-turbo", ["max"]],
    ["Zhipu GLM en", "glm-5.3", ["low", "high", "max"], "max"],
    // SiliconFlow .com 的 M3：平台级 enable_thinking 布尔开关
    ["SiliconFlow en", "MiniMaxAI/MiniMax-M3", ["none", "high"]],
    // SiliconFlow .cn：平台仅 high/max，显式 high 与预设配置一致。
    ["SiliconFlow", "deepseek-ai/DeepSeek-V4-Flash", ["high", "max"], "high"],
    // 聚合平台尚未确认新 GLM 的开关/effort；单档不下发推理控制参数。
    ["Novita AI", "zai-org/glm-5.3", ["high"]],
    // StepFun 官方两站模型页+reasoning 指南
    ["StepFun", "step-3.7-flash", ["low", "medium", "high"]],
    ["StepFun", "step-3.5-flash-2603", ["low", "high"]],
    ["StepFun en", "step-3.7-flash", ["low", "medium", "high"]],
    ["StepFun en", "step-3.5-flash-2603", ["low", "high"]],
    // OpenCode Go（Zen 网关）
    ["OpenCode Go", "glm-5.3", ["low", "high", "max"], "high"],
    ["OpenCode Go", "glm-5.3-flash", ["low", "high", "max"], "high"],
    ["OpenCode Go", "kimi-k3.1-pro", ["max"]],
    ["OpenCode Go", "deepseek-v4.1-flash", ["low", "high", "max"]],
    // 千问官方 Codex 页
    ["千问AI平台", "qwen3.8-max", ["low", "medium", "xhigh"], "xhigh"],
    ["千问AI平台", "qwen3.8-2.4t-a95b", ["low", "medium", "xhigh"], "xhigh"],
    ["千问AI平台", "qwen3.8-27b", ["low", "medium", "xhigh"], "xhigh"],
    ["QwenCloud", "qwen3.8-2.4t-a95b", ["low", "medium", "xhigh"], "xhigh"],
    ["QwenCloud", "qwen3.8-27b", ["low", "medium", "xhigh"], "xhigh"],
    // Ollama 本机（原生 Responses 直连）
    ["Ollama", "gpt-oss:20b", ["low", "medium", "high"]],
    ["Ollama", "gpt-oss:120b", ["low", "medium", "high"]],
    ["Ollama", "qwen3.5", ["none", "high"]],
    // LM Studio 本机（原生 Responses 直连）
    ["LM Studio", "openai/gpt-oss-20b", ["low", "medium", "high"]],
    // llama.cpp 本机（原生 Responses 直连）
    ["llama.cpp", "ggml-org/Qwen3-Coder-30B-A3B-Instruct-Q8_0-GGUF", ["high"]],
    // vLLM 本机（原生 Responses 直连）
    ["vLLM", "Qwen/Qwen3.6-27B", ["none", "high"]],
  ];
  it.each(EXPECTED)(
    "%s / %s declares the vendor-documented levels",
    (presetName, modelId, levels, expectedDefault) => {
      const model = catalogModel(presetName, modelId);
      expect(model.reasoningLevels).toEqual(levels);
      // 显式默认来源见各预设注释；未声明时仍保留后端的 fallback 行为。
      expect(model.defaultReasoningLevel).toBe(expectedDefault);
    },
  );
  it("keeps deliberately-unfilled presets unfilled", () => {
    const UNFILLED: Array<[string, string]> = [
      ["OpenCode Go", "mimo-v2.6-pro"],
      // StepFun 无后缀 3.5-flash：官方未暴露 effort，单一常开思考态
      ["StepFun", "step-3.5-flash"],
      ["StepFun en", "step-3.5-flash"],
      // Mistral AI：第一版不下发推理参数、不填档位
      ["Mistral AI", "mistral-medium-3-5"],
      ["Mistral AI", "mistral-small-2603"],
    ];
    for (const [presetName, modelId] of UNFILLED) {
      const model = catalogModel(presetName, modelId);
      expect(
        model.reasoningLevels,
        `${presetName}/${modelId} must stay unfilled`,
      ).toBeUndefined();
    }
  });
  it("only ever declares canonical Codex efforts", () => {
    for (const preset of codexProviderPresets) {
      for (const model of preset.modelCatalog ?? []) {
        for (const level of model.reasoningLevels ?? []) {
          expect(
            CANONICAL_EFFORTS,
            `${preset.name}/${model.model} level "${level}"`,
          ).toContain(level);
        }
        if (model.defaultReasoningLevel !== undefined) {
          expect(model.reasoningLevels ?? []).toContain(
            model.defaultReasoningLevel,
          );
        }
      }
    }
  });
});
