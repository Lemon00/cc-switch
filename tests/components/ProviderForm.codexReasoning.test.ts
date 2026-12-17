import { describe, expect, it } from "vitest";
import { normalizeCodexChatReasoningForSave } from "@/components/providers/forms/helpers/codexFormSave";
import type { CodexChatReasoning } from "@/types";
import cases from "../fixtures/codex-chat-reasoning.json";

describe("Codex reasoning metadata saved by the form", () => {
  // The core proxy consumes this same fixture and checks outgoing request bodies.
  it.each(cases)("$name", ({ input, saved }) => {
    expect(
      JSON.parse(
        JSON.stringify(
          normalizeCodexChatReasoningForSave(input as CodexChatReasoning),
        ),
      ),
    ).toEqual(saved);
    expect(
      JSON.parse(
        JSON.stringify(
          normalizeCodexChatReasoningForSave(saved as CodexChatReasoning),
        ),
      ),
    ).toEqual(saved);
  });

  it("keeps unconfigured cards on automatic inference", () => {
    expect(normalizeCodexChatReasoningForSave()).toBeUndefined();
    expect(normalizeCodexChatReasoningForSave({})).toBeUndefined();
  });
});
