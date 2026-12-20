import { describe, expect, it } from "vitest";
import { extractCodexBaseUrl } from "@/utils/providerConfigUtils";
import {
  opencodeProviderPresets,
  opencodePackages,
  OPENCODE_PRESET_MODEL_VARIANTS,
} from "@/config/opencodeProviderPresets";
import { codexProviderPresets } from "@/config/codexProviderPresets";
import {
  groupPresetRows,
  presetVersionLayout,
} from "@/components/providers/forms/presetGroups";
describe("AWS Bedrock OpenCode Provider Presets", () => {
  it("should include @ai-sdk/amazon-bedrock in provider packages", () => {
    const bedrockPkg = opencodePackages.find(
      (p) => p.value === "aisdk:@ai-sdk/amazon-bedrock",
    );
    expect(bedrockPkg).toBeDefined();
    expect(bedrockPkg!.label).toBe("Amazon Bedrock");
  });
  it("should include Bedrock model variants", () => {
    const variants = OPENCODE_PRESET_MODEL_VARIANTS["@ai-sdk/amazon-bedrock"];
    expect(variants).toBeDefined();
    expect(variants.length).toBeGreaterThan(0);
    const opusModel = variants.find((v) =>
      v.id.includes("anthropic.claude-opus-5"),
    );
    expect(opusModel).toBeDefined();
  });
  const bedrockPreset = opencodeProviderPresets.find(
    (p) => p.name === "AWS Bedrock",
  );
  it("should include AWS Bedrock preset", () => {
    expect(bedrockPreset).toBeDefined();
  });
  it("Bedrock preset should use @ai-sdk/amazon-bedrock provider package", () => {
    expect(bedrockPreset!.settingsConfig.package).toBe(
      "aisdk:@ai-sdk/amazon-bedrock",
    );
  });
  it("Bedrock preset should have region in settings", () => {
    expect(bedrockPreset!.settingsConfig.settings).toHaveProperty("region");
  });
  it("Bedrock preset should have cloud_provider category", () => {
    expect(bedrockPreset!.category).toBe("cloud_provider");
  });
  it("Bedrock preset should have template values for AWS credentials", () => {
    expect(bedrockPreset!.templateValues).toBeDefined();
    expect(bedrockPreset!.templateValues!.region).toBeDefined();
    expect(bedrockPreset!.templateValues!.region.editorValue).toBe("us-west-2");
    expect(bedrockPreset!.templateValues!.accessKeyId).toBeDefined();
    expect(bedrockPreset!.templateValues!.secretAccessKey).toBeDefined();
  });
  it("Bedrock preset should include Claude models", () => {
    const models = bedrockPreset!.settingsConfig.models;
    expect(models).toBeDefined();
    const modelIds = Object.keys(models!);
    expect(modelIds.some((id) => id.includes("anthropic.claude"))).toBe(true);
  });
  it("does not offer retired Kimi presets", () => {
    expect(
      opencodeProviderPresets.some((p) => /^Kimi(?: |$)/.test(p.name)),
    ).toBe(false);
  });
  it("Xiaomi MiMo presets should include official OpenCode model metadata", () => {
    const presets = ["Xiaomi MiMo", "Xiaomi MiMo Token Plan (China)"].map(
      (name) => opencodeProviderPresets.find((preset) => preset.name === name),
    );
    for (const preset of presets) {
      expect(preset).toBeDefined();
      expect(preset!.settingsConfig.models["mimo-v2.6-pro"]).toMatchObject({
        limit: { context: 1048576, output: 131072 },
        capabilities: { input: ["text", "image"], output: ["text"] },
      });
      expect(preset!.settingsConfig.models["mimo-v2.6-flash"]).toMatchObject({
        limit: { context: 1048576, output: 131072 },
        capabilities: { input: ["text", "image"], output: ["text"] },
      });
    }
  });
  it("Qwen presets should declare image/video input only for qwen3.8 models", () => {
    const mediaPresets = [
      "千问AI平台",
      "千问AI平台 Token Plan",
      "QwenCloud",
      "QwenCloud Token Plan",
    ].map((name) =>
      opencodeProviderPresets.find((preset) => preset.name === name),
    );
    for (const preset of mediaPresets) {
      expect(preset).toBeDefined();
      for (const modelId of ["qwen3.8-max", "qwen3.8-flash"]) {
        expect(preset!.settingsConfig.models[modelId]).toMatchObject({
          capabilities: { input: ["text", "image", "video"], output: ["text"] },
        });
      }
    }
    // 显式声明会让代理停止剥离图片，因此不支持图片输入的模型必须留空。
    for (const name of ["QwenCloud", "QwenCloud Token Plan"]) {
      const preset = opencodeProviderPresets.find((p) => p.name === name);
      expect(
        preset!.settingsConfig.models["qwen3.7-max"]?.capabilities?.input,
      ).toBeUndefined();
    }
    const forCoding = opencodeProviderPresets.find(
      (p) => p.name === "QwenCloud For Coding",
    );
    expect(forCoding).toBeDefined();
    for (const model of Object.values(forCoding!.settingsConfig.models)) {
      expect(model.capabilities?.input).toBeUndefined();
    }
  });
});
describe("OpenCode preset reasoning flags", () => {
  // OpenCode 只给 reasoning 为真的模型生成思考档位；CC Switch 写的供应商 key
  // 对不上 models.dev，不写就一个档位都没有。
  const models = opencodeProviderPresets.flatMap((preset) =>
    Object.entries(preset.settingsConfig.models ?? {}).map(([id, model]) => ({
      preset: preset.name,
      id,
      model,
    })),
  );
  it("marks Claude, GPT and DeepSeek V4 models as reasoning", () => {
    const expected = models.filter(({ id }) =>
      /claude-|gpt-[56]|deepseek-v4/.test(id),
    );
    expect(expected.length).toBeGreaterThan(0);
    for (const { preset, id, model } of expected) {
      expect(model.capabilities?.reasoning, `${preset} / ${id}`).toMatchObject({
        supported: true,
      });
    }
  });
  it("never claims reasoning on a model whose thinking is turned off", () => {
    for (const { preset, id, model } of models) {
      const thinking = (
        model.options as {
          thinking?: {
            type?: string;
          };
        }
      )?.thinking;
      if (thinking?.type === "disabled") {
        expect(model.capabilities?.reasoning, `${preset} / ${id}`).not.toMatchObject(
          { supported: true },
        );
      }
    }
  });
  it("offers only OpenCode Go DeepSeek V4.1 Flash's low / high / max efforts", () => {
    const goFlash = opencodeProviderPresets.find(
      (p) => p.name === "OpenCode Go",
    )?.settingsConfig.models?.["deepseek-v4.1-flash"];
    expect(goFlash?.variants).toEqual([
      { id: "low", reasoningEffort: "low" },
      { id: "medium", disabled: true },
      { id: "high", reasoningEffort: "high" },
      { id: "max", reasoningEffort: "max" },
    ]);
  });
});
describe("OpenCode preset model limits", () => {
  // OpenCode V2 要求 limit 同时带 context 和 output，
  // 缺一个整份 opencode.json 报 Configuration is invalid，所有供应商一起不可用。
  it("declares both context and output whenever a limit is set", () => {
    for (const preset of opencodeProviderPresets) {
      expect(preset.settingsConfig).not.toHaveProperty("npm");
      expect(preset.settingsConfig).not.toHaveProperty("options");
      expect(preset.settingsConfig).toHaveProperty("package");
      expect(preset.settingsConfig).toHaveProperty("settings");
      if (preset.settingsConfig.package.startsWith("@ai-sdk/")) {
        throw new Error(`${preset.name} is missing the aisdk: loader prefix`);
      }
      for (const [id, model] of Object.entries(
        preset.settingsConfig.models ?? {},
      )) {
        expect(model, `${preset.name} / ${id}`).not.toHaveProperty("reasoning");
        expect(model, `${preset.name} / ${id}`).not.toHaveProperty("modalities");
        if (model.variants !== undefined) {
          expect(Array.isArray(model.variants), `${preset.name} / ${id}`).toBe(
            true,
          );
          expect(model.variants).toEqual(
            expect.arrayContaining([expect.objectContaining({ id: expect.any(String) })]),
          );
        }
        if (model.limit === undefined) continue;
        expect(model.limit.context, `${preset.name} / ${id}`).toBeTypeOf(
          "number",
        );
        expect(model.limit.output, `${preset.name} / ${id}`).toBeTypeOf(
          "number",
        );
      }
    }
  });
});
describe("SiliconFlow OpenCode provider presets", () => {
  it.each(["SiliconFlow", "SiliconFlow en"])(
    "%s includes the current Codex preset models at the matching endpoint",
    (name) => {
      const preset = opencodeProviderPresets.find(
        (item) => item.name === name,
      )!;
      const codex = codexProviderPresets.find((item) => item.name === name)!;
      expect(preset).toBeDefined();
      expect(codex).toBeDefined();
      expect(preset.settingsConfig.package).toBe(
        "aisdk:@ai-sdk/openai-compatible",
      );
      expect(preset.settingsConfig.settings.baseURL).toBe(
        extractCodexBaseUrl(codex.config),
      );
      expect(preset.settingsConfig.settings.apiKey).toBe("");
      const codexModels = codex.modelCatalog ?? [];
      expect(codexModels.length).toBeGreaterThan(0);
      expect(Object.keys(preset.settingsConfig.models)).toEqual(
        expect.arrayContaining(codexModels.map((model) => model.model)),
      );
      for (const model of codexModels) {
        expect(preset.settingsConfig.models[model.model].limit?.context).toBe(
          model.contextWindow,
        );
        expect(
          preset.settingsConfig.models[model.model].capabilities?.reasoning,
        ).toMatchObject({ supported: true });
      }
      expect(preset.category).toBe("aggregator");
      expect(preset.partnerPromotionKey).toBe(codex.partnerPromotionKey);
      expect(preset.icon).toBe(codex.icon);
    },
  );
  it("groups both regions into one provider with a region selector", () => {
    const entries = opencodeProviderPresets.map((preset, index) => ({
      id: `opencode-${index}`,
      preset,
    }));
    const rows = groupPresetRows(entries).filter((row) =>
      row.versions.some(({ preset }) => preset.name.startsWith("SiliconFlow")),
    );
    expect(rows).toHaveLength(1);
    expect(rows[0].family).toBe("siliconflow");
    expect(rows[0].versions.map(({ preset }) => preset.regionKey)).toEqual([
      "cn",
      "intl",
    ]);
    expect(presetVersionLayout(rows[0].versions)).toEqual({
      kind: "single",
      dimension: "region",
    });
  });
});
