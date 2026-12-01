import { describe, expect, it } from "vitest";
import { codexProviderPresets } from "@/config/codexProviderPresets";
describe("Volcengine Doubao Codex preset", () => {
  const DOUBAO_MODEL_ID = "doubao-seed-2-1-pro-260915";
  const EXPECTED_CONTEXT_WINDOW = 262144;
  it("declares the doubao context window", () => {
    const codexPreset = codexProviderPresets.find(
      (item) => item.name === "Volcengine Doubao",
    );
    const codexModel = (codexPreset?.modelCatalog ?? []).find(
      (model) => model.model === DOUBAO_MODEL_ID,
    );
    expect(codexModel, "Codex Volcengine Doubao catalog model").toBeDefined();
    expect(codexModel?.contextWindow).toBe(EXPECTED_CONTEXT_WINDOW);
  });
});
