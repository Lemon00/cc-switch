import { screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../../../utils/testQueryClient";
import { describe, expect, it } from "vitest";
import { getAgentReaderStyle } from "@/lib/sessions/agentStyles";
import { transcriptToMarkdown } from "@/components/sessions/reader/exportMarkdown";
import { StepMetaText } from "@/components/sessions/reader/rowStyles";
import { buildTurns } from "@/lib/sessions/turns";
import { formatMoneyCompact, USD_DISPLAY } from "@/components/usage/format";
import { fixtures } from "./helpers";
// 会话阅读页的费用只来自 OpenCode 的 step-finish，本机常常没有这类数据，
// 这里把「界面显示」和「导出 Markdown」两条出口各钉一次。
describe("session reader step cost", () => {
  it("preserves image-only final replies in Markdown exports", () => {
    const style = getAgentReaderStyle("codex");
    const turns = buildTurns(
      [
        {
          role: "assistant",
          content: "",
          blocks: [
            {
              type: "image",
              image: {
                source: { kind: "local_file", path: "/tmp/chart.png" },
                mediaType: "image/png",
                size: 100,
                alt: "Generated chart",
              },
            },
          ],
        },
      ],
      { style },
    );
    const markdown = transcriptToMarkdown("Image reply", turns, {
      style,
      appName: "Codex",
      youLabel: "You",
      t: (key) => key,
      formatCost: String,
    });
    expect(markdown).toContain("**Codex**");
    expect(markdown).toContain("[Generated chart]");
  });
  it("renders the step cost through the shared money formatter", () => {
    render(
      <StepMetaText
        meta={{
          status: "success",
          glyph: "●",
          tone: "success",
          tokens: 28500,
          costUsd: 0.0123,
        }}
      />,
    );
    expect(screen.getByText("$0.012")).toBeInTheDocument();
  });
  it("writes step costs into the exported markdown with the given formatter", () => {
    const style = getAgentReaderStyle("opencode");
    const markdown = transcriptToMarkdown(
      "OpenCode",
      buildTurns(fixtures.opencode, { style }),
      {
        style,
        appName: "OpenCode",
        youLabel: "You",
        t: (key) => key,
        formatCost: (usd) => formatMoneyCompact(usd, USD_DISPLAY),
      },
    );
    expect(markdown).toContain("$0.0081");
  });
});
