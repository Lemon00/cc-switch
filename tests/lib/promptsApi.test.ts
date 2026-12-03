import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vitest";
import { promptsApi } from "@/lib/api/prompts";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("prompt editor snapshot IPC", () => {
  it("returns the operation receipt used to guard undo", async () => {
    const receipt = {
      prompt: { id: "b", name: "B", content: "next", enabled: true },
      previousActive: {
        id: "a",
        name: "A",
        content: "backfilled",
        enabled: false,
      },
      fileContent: "next",
      fileWasBlank: false,
    };
    vi.mocked(invoke).mockResolvedValueOnce(receipt);
    await expect(promptsApi.enablePrompt("codex", "b")).resolves.toEqual(
      receipt,
    );
    expect(invoke).toHaveBeenLastCalledWith("enable_prompt", {
      app: "codex",
      id: "b",
    });
    vi.mocked(invoke).mockResolvedValueOnce(receipt);
    await expect(
      promptsApi.upsertPrompt("codex", "b", receipt.prompt),
    ).resolves.toEqual(receipt);
  });
  it("reads names and counts without invoking native reconciliation or loading bodies", async () => {
    const summaries = {
      sample: { id: "sample", name: "Sample", enabled: true },
    };
    vi.mocked(invoke).mockResolvedValueOnce(summaries);
    await expect(promptsApi.getSummaries("codex")).resolves.toEqual(summaries);
    expect(invoke).toHaveBeenLastCalledWith("get_prompt_summaries", {
      app: "codex",
    });
  });
  it.each([null, "", "  中文\r\n"])(
    "preserves native file content %j",
    async (fileContent) => {
      const snapshot = { prompts: {}, fileContent };
      vi.mocked(invoke).mockResolvedValueOnce(snapshot);
      await expect(promptsApi.getSnapshot("codex")).resolves.toEqual(snapshot);
      expect(invoke).toHaveBeenLastCalledWith("get_prompt_snapshot", {
        app: "codex",
      });
    },
  );

  it("propagates failures instead of constructing a partial snapshot", async () => {
    vi.mocked(invoke).mockRejectedValueOnce("native read failed");
    await expect(promptsApi.getSnapshot("claude")).rejects.toBe(
      "native read failed",
    );
  });
});
