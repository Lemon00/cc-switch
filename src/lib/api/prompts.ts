import { invoke } from "@tauri-apps/api/core";
import type { AppId } from "./types";
export interface Prompt {
  id: string;
  name: string;
  content: string;
  description?: string;
  enabled: boolean;
  createdAt?: number;
  updatedAt?: number;
}
/** 提示词目标文件：path 是完整路径（复制用），displayPath 把主目录写成 ~（显示用）。 */
export interface PromptFileLocation {
  path: string;
  displayPath: string;
}
export interface PromptWriteExpectation {
  prompt: Prompt | null;
  fileContent: string | null;
}
export interface PromptSnapshot {
  prompts: Record<string, Prompt>;
  fileContent: string | null;
}
export interface PromptMutationReceipt {
  prompt: Prompt;
  previousActive: Prompt | null;
  fileContent: string | null;
  fileWasBlank: boolean;
}
export type PromptSummary = Pick<Prompt, "id" | "name" | "enabled">;
export const promptsApi = {
  openFolder: (app: AppId) => invoke<boolean>("open_prompt_folder", { app }),
  async getSummaries(app: AppId): Promise<Record<string, PromptSummary>> {
    return await invoke("get_prompt_summaries", { app });
  },
  async getSnapshot(app: AppId): Promise<PromptSnapshot> {
    return await invoke("get_prompt_snapshot", { app });
  },
  async getPrompts(app: AppId): Promise<Record<string, Prompt>> {
    return await invoke("get_prompts", { app });
  },
  async upsertPrompt(
    app: AppId,
    id: string,
    prompt: Prompt,
    expected?: PromptWriteExpectation,
  ): Promise<PromptMutationReceipt> {
    return await invoke("upsert_prompt", {
      app,
      id,
      prompt,
      ...(expected ? { expected } : {}),
    });
  },
  async deletePrompt(app: AppId, id: string, expected?: Prompt): Promise<void> {
    return await invoke("delete_prompt", {
      app,
      id,
      ...(expected ? { expected } : {}),
    });
  },
  async enablePrompt(
    app: AppId,
    id: string,
    expected?: {
      target: Prompt;
      active: Prompt | null;
      fileContent: string | null;
    },
  ): Promise<PromptMutationReceipt> {
    return await invoke("enable_prompt", {
      app,
      id,
      ...(expected ? { expected } : {}),
    });
  },
  async importRecord(app: AppId): Promise<Prompt> {
    return await invoke("import_prompt_record", { app });
  },
  async importFromFile(app: AppId): Promise<string> {
    return await invoke("import_prompt_from_file", { app });
  },
  async getCurrentFileContent(app: AppId): Promise<string | null> {
    return await invoke("get_current_prompt_file_content", { app });
  },
  async getFileLocation(app: AppId): Promise<PromptFileLocation> {
    return await invoke("get_prompt_file_location", { app });
  },
};
