import { describe, expect, it } from "vitest";
import {
  codexPresetModelSources,
  opencodePresetModelSources,
} from "@/config/presetModelMetadata";
import { OPENCODE_PRESET_MODEL_VARIANTS } from "@/config/opencodeProviderPresets";
import {
  GPT_CONTEXT_WINDOW_CAP,
  isGptModelId,
  resolveModelMetadata,
} from "@/lib/modelMetadata";
import type { ModelsDevResponse } from "@/lib/modelsDev";
describe("preset model metadata sources", () => {
  it.each([
    ["codex", codexPresetModelSources],
    ["opencode", opencodePresetModelSources],
  ])("collects reviewed model values from %s presets", (_app, sources) => {
    const list = sources();
    expect(list.length).toBeGreaterThan(0);
    expect(sources()).toBe(list);
    for (const source of list) {
      expect(source.baseUrl).toBeTruthy();
      expect(source.models.size).toBeGreaterThan(0);
    }
  });
  it("keeps a provider preset's own window over the vendor default", () => {
    // OpenCode Go 的 glm-5.3 是 1000000，高于/不同于 modelsDev 的默认占位值，预设应优先命中。
    const modelsDev: ModelsDevResponse = {
      zhipuai: {
        api: "https://open.bigmodel.cn/api/paas/v4",
        models: { "glm-5.3": { limit: { context: 1048576 } } },
      },
    };
    expect(
      resolveModelMetadata("glm-5.3", {
        baseUrl: "https://opencode.ai/zen/go/v1",
        presets: codexPresetModelSources(),
        modelsDev,
      })?.contextWindow,
    ).toBe(1000000);
  });
  it("reads OpenCode limits from the preset for the same address", () => {
    expect(
      resolveModelMetadata("deepseek-flash", {
        baseUrl: "https://api.deepseek.com/v1",
        presets: opencodePresetModelSources(),
      }),
    ).toMatchObject({
      contextWindow: 1000000,
      maxOutputTokens: 384000,
      inputModalities: ["text", "image"],
    });
  });
  it("uses V2 capabilities when filling model metadata", () => {
    const source = opencodePresetModelSources().find(
      ({ baseUrl }) => baseUrl === "https://api.deepseek.com/v1",
    );
    expect(source?.models.get("deepseek-flash")).toMatchObject({
      inputModalities: ["text", "image"],
    });
  });
  it("caps GPT windows at the subscription window except on API-billed platforms", () => {
    // 这几家按 API 计费，GPT 窗口就是 OpenAI API 的 1.05M；其余（中转多走订阅）一律封顶。
    const apiBilledHosts = new Set(["openrouter.ai", "api.cloudflare.com"]);
    const windows: [string | null, string, number | undefined][] = [
      ...[codexPresetModelSources, opencodePresetModelSources].flatMap(
        (sources) =>
          sources().flatMap((source) =>
            [...source.models].map(
              ([id, metadata]) =>
                [
                  new URL(source.baseUrl).hostname,
                  id,
                  metadata.contextWindow,
                ] as [string, string, number | undefined],
            ),
          ),
      ),
      // 不带地址的通用目录：没有例外。
      ...Object.values(OPENCODE_PRESET_MODEL_VARIANTS)
        .flat()
        .map(
          (variant) =>
            [null, variant.id, variant.contextLimit] as [
              null,
              string,
              number | undefined,
            ],
        ),
    ];
    const gptWindows = windows.filter(([, id]) => isGptModelId(id));
    expect(gptWindows.length).toBeGreaterThan(0);
    expect(
      gptWindows.filter(
        ([host, , window]) =>
          window !== undefined &&
          window > GPT_CONTEXT_WINDOW_CAP &&
          !(host && apiBilledHosts.has(host)),
      ),
    ).toEqual([]);
  });
});
