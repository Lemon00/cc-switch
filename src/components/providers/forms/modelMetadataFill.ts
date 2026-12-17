// 从拉取列表选中模型后，把查到的已知参数换成各应用的字段格式补进这一行。
// 统一规则：只补空着的字段，用户填过的值一律不动；布尔和模态只往「支持」方向补。
interface AgyFillableModel {
  maxTokens?: string;
  maxOutputTokens?: string;
  effortVariants?: string[];
  supportsImages?: boolean;
}
import type { KnownModelMetadata } from "@/lib/modelMetadata";
import type { CodexCatalogModel, OpenCodeModel } from "@/types";
/** 补全前后是否不同：没补上任何字段时不提示用户。 */
export const metadataFilledAnything = (before: unknown, after: unknown) =>
  JSON.stringify(before) !== JSON.stringify(after);
const isBlank = (value: unknown) =>
  value === undefined || value === null || String(value).trim() === "";
export function fillCodexCatalogModel<T extends CodexCatalogModel>(
  row: T,
  metadata: KnownModelMetadata,
  knownLevels: readonly string[],
): T {
  const next = { ...row };
  if (isBlank(row.contextWindow) && metadata.contextWindow) {
    next.contextWindow = String(metadata.contextWindow);
  }
  if (!row.reasoningLevels?.length && metadata.reasoningEfforts) {
    // 按 Codex 的档位顺序排，丢掉它不认识的值。
    const levels = knownLevels.filter((level) =>
      metadata.reasoningEfforts?.includes(level),
    );
    if (levels.length > 0) next.reasoningLevels = levels;
  }
  // 只补「支持图片」：没写时后端按注册表判断、认不出就当支持；查到只收文字就写
  // ["text"] 会关掉 Codex 的图片入口，而编辑界面又没有改回来的地方（#8682）。
  // 查到收音频的一并写上 audio，Codex 才会把音频附件当音频发，而不是发成文件路径。
  if (!row.inputModalities && metadata.inputModalities?.includes("image")) {
    next.inputModalities = metadata.inputModalities.includes("audio")
      ? ["text", "image", "audio"]
      : ["text", "image"];
  } else if (
    !row.inputModalities &&
    metadata.inputModalities?.includes("audio")
  ) {
    next.inputModalities = ["text", "audio"];
  }
  return next;
}
export function fillOpenCodeModel(
  model: OpenCodeModel,
  metadata: KnownModelMetadata,
): OpenCodeModel {
  const next = { ...model };
  const limit = { ...(model.limit ?? {}) };
  if (isBlank(limit.context) && metadata.contextWindow) {
    limit.context = metadata.contextWindow;
  }
  if (isBlank(limit.output) && metadata.maxOutputTokens) {
    limit.output = metadata.maxOutputTokens;
  }
  if (Object.keys(limit).length > 0) next.limit = limit;
  if (model.modalities === undefined && metadata.inputModalities) {
    next.modalities = {
      input: metadata.inputModalities,
      output: metadata.outputModalities ?? ["text"],
    };
  }
  // OpenCode 只给 reasoning 为真的模型生成思考档位（ctrl+t）。只补 true：
  // 写 false 会盖住 models.dev 同名条目，用户明确写的 false 也不动。
  if (model.reasoning === undefined && metadata.reasoning === true) {
    next.reasoning = true;
  }
  return next;
}

export function fillAgyModel<T extends AgyFillableModel>(
  row: T,
  metadata: KnownModelMetadata,
  knownLevels: readonly string[],
): T {
  const next = { ...row };
  if (!row.effortVariants?.length && metadata.reasoningEfforts) {
    const levels = knownLevels.filter((level) =>
      metadata.reasoningEfforts?.includes(level),
    );
    if (levels.length > 0) next.effortVariants = levels;
  }
  const context = isBlank(row.maxTokens)
    ? metadata.contextWindow
    : Number(row.maxTokens);
  if (isBlank(row.maxTokens) && metadata.contextWindow) {
    next.maxTokens = String(metadata.contextWindow);
  }
  const metadataOutputLimit = metadata.maxOutputTokens;
  if (
    isBlank(row.maxOutputTokens) &&
    Number.isFinite(context) &&
    context !== undefined &&
    context >= 2 &&
    metadataOutputLimit !== undefined &&
    Number.isFinite(metadataOutputLimit) &&
    metadataOutputLimit > 0
  ) {
    const outputLimit = Math.min(metadataOutputLimit, Math.floor(context / 2));
    if (outputLimit > 0) next.maxOutputTokens = String(outputLimit);
  }
  // 图片输入只往「支持」补；openai 协议下后端不投影，照存不影响
  if (metadata.inputModalities?.includes("image")) next.supportsImages = true;
  return next;
}
