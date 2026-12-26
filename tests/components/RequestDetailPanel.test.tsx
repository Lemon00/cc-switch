import { fireEvent, screen } from "@testing-library/react";
import { renderWithQueryClient as render } from "../utils/testQueryClient";
import { describe, expect, it, vi } from "vitest";
import { RequestDetailPanel } from "@/components/usage/RequestDetailPanel";
import type { RequestLog } from "@/types/usage";
const useRequestDetailMock = vi.hoisted(() => vi.fn());
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: Record<string, unknown>) =>
      options && "value" in options ? `${key}:${options.value}` : key,
    i18n: { resolvedLanguage: "en", language: "en" },
  }),
}));
vi.mock("@/lib/query/usage", () => ({
  useRequestDetail: (id: string) => useRequestDetailMock(id),
}));
const log = (overrides: Partial<RequestLog>): RequestLog => ({
  requestId: "req_1",
  providerId: "p1",
  providerName: "ChatGPT",
  appType: "claude",
  model: "claude-opus-5-5",
  costMultiplier: "1",
  inputTokens: 3066,
  outputTokens: 1512,
  cacheReadTokens: 71300,
  cacheCreationTokens: 2048,
  inputCostUsd: "0.0123",
  outputCostUsd: "0.0302",
  cacheReadCostUsd: "0.0143",
  cacheCreationCostUsd: "0.0102",
  totalCostUsd: "0.0670",
  isStreaming: true,
  latencyMs: 26400,
  firstTokenMs: 3200,
  statusCode: 200,
  createdAt: 1759212000,
  ...overrides,
});
const renderWith = (request: RequestLog) => {
  useRequestDetailMock.mockReturnValue({ data: request, isLoading: false });
  render(
    <RequestDetailPanel requestId={request.requestId} onClose={vi.fn()} />,
  );
};
describe("RequestDetailPanel", () => {
  it("shows the attributed provider name as reference for session logs", () => {
    renderWith(
      log({
        appType: "opencode",
        providerId: "_opencode_session",
        providerName: "OpenCode (Session)",
        attributedProviderName: "OpenCode real",
        dataSource: "opencode_session",
      }),
    );
    expect(screen.getByText("OpenCode real")).toHaveAttribute(
      "title",
      "OpenCode real\nusage.sessionProvider.label",
    );
  });
  it.each(["constructor", "toString", "__proto__"])(
    "displays a provider named %s literally",
    (providerName) => {
      renderWith(log({ providerName }));
      expect(screen.getByText(providerName)).toHaveAttribute(
        "title",
        providerName,
      );
    },
  );
  it("keeps a real reference name even if it matches a placeholder", () => {
    renderWith(
      log({
        providerId: "_agy_session",
        appType: "agy",
        providerName: "Antigravity (Session)",
        attributedProviderName: "Codex (Session)",
        dataSource: "agy_session",
      }),
    );
    expect(screen.getByText("Codex (Session)")).toHaveAttribute(
      "title",
      "Codex (Session)\nusage.sessionProvider.label",
    );
  });
  it.each([
    ["proxy", "Codex (Session)"],
    ["opencode_session", "Codex (Session)"],
    ["dsh_session", "DeepSeek Harness (OAuth)"],
  ])("shows the real card name and ID on %s", (dataSource, providerName) => {
    renderWith(log({ providerId: "my-provider", providerName, dataSource }));
    expect(screen.getByText(providerName)).toHaveAttribute(
      "title",
      providerName,
    );
    expect(screen.getByText("my-provider")).toBeVisible();
  });
  it("keeps OAuth session IDs internal", () => {
    renderWith(
      log({
        dataSource: "dsh_session",
        providerId: "_dsh_account_session",
        providerName: "DeepSeek Harness (OAuth)",
      }),
    );
    expect(
      screen.getByText("usage.sessionAccountProvider.short"),
    ).toBeVisible();
    expect(screen.queryByText("_dsh_account_session")).toBeNull();
  });
  it("distinguishes unreported Codex writes from measured writes", () => {
    renderWith(log({ appType: "codex", cacheCreationTokens: 0 }));
    expect(screen.getByTitle("usage.cacheWriteNotReported")).toHaveTextContent(
      "—",
    );
  });
  it("separates fresh input from Codex cache reads and writes", () => {
    renderWith(
      log({
        appType: "codex",
        inputTokens: 1000,
        freshInputTokens: 100,
        cacheCreationTokens: 600,
        cacheReadTokens: 300,
      }),
    );
    expect(screen.getByText("100 (usage.rawInputLabel: 1,000)")).toBeVisible();
    expect(screen.getByText("600")).toBeVisible();
    expect(screen.getByText("300")).toBeVisible();
  });
  it("does not present elapsed time to headers as a finished attempt", () => {
    renderWith(
      log({
        dataSource: "attempt",
        outcome: "headers_received",
        latencyMs: 100,
      }),
    );
    expect(screen.queryByText("usage.detail.duration")).toBeNull();
  });
  it("explains candidate order, exclusion and the retry stop reason", () => {
    renderWith(
      log({
        routingDecision: {
          schemaVersion: 1,
          strategy: "priority",
          pool: "group/m",
          affinity: "hit",
          candidates: [
            { providerId: "a", reason: "eligible" },
            { providerId: "b", reason: "circuit_open" },
          ],
          order: ["a", "c"],
          selectedProvider: "c",
          stopReason: "retry_limit",
        },
      }),
    );
    expect(screen.getByText("routing.priority")).toBeInTheDocument();
    expect(screen.getByText("routing.hit")).toBeInTheDocument();
    expect(screen.getByText("a → c")).toBeInTheDocument();
    expect(screen.getByText("routing.circuit_open")).toBeInTheDocument();
    expect(screen.getByText("routing.retry_limit")).toBeInTheDocument();
  });
  it("shows speed, first token and duration for routed requests", () => {
    renderWith(log({}));
    expect(screen.getByText("usage.requestDetail")).toBeInTheDocument();
    // 1512 / (26.4 - 3.2) ≈ 65
    expect(screen.getByText("usage.speedValue:65")).toBeInTheDocument();
    expect(screen.getByText("3.2s")).toBeInTheDocument();
    expect(screen.getByText("26.4s")).toBeInTheDocument();
    expect(screen.getByText("$0.0670")).toBeInTheDocument();
  });
  it("explains why short outputs have no speed", () => {
    renderWith(log({ outputTokens: 64, latencyMs: 2400, firstTokenMs: 1900 }));
    expect(screen.getByText("usage.detail.speedTooFew")).toBeInTheDocument();
  });
  it("explains why buffered burst outputs have no speed", () => {
    renderWith(log({ outputTokens: 2_000, latencyMs: 350, firstTokenMs: 200 }));

    expect(screen.getByText("usage.detail.speedBurst")).toBeInTheDocument();
  });

  it("shows an estimated speed and duration for session logs", () => {
    renderWith(
      log({
        dataSource: "session_log",
        firstTokenMs: undefined,
        outputTokens: 1800,
        latencyMs: 20000,
      }),
    );
    // 1800 / 20 s，含首字等待
    expect(
      screen.getByText("usage.speedEstimatedValue:90"),
    ).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.durationEstimated"),
    ).toBeInTheDocument();
    expect(screen.getByText("20.0s")).toBeInTheDocument();
    expect(screen.queryByText("usage.detail.firstToken")).toBeNull();
  });
  it.each(["codex_session", "kimi_session"])(
    "shows the estimated first token for %s",
    (dataSource) => {
      renderWith(
        log({
          dataSource,
          firstTokenMs: 3300,
          outputTokens: 1800,
          latencyMs: 20000,
        }),
      );
      expect(
        screen.getByText("usage.detail.firstTokenEstimated"),
      ).toBeInTheDocument();
      expect(screen.getByText("3.3s")).toBeInTheDocument();
      // 速度仍按整段耗时估
      expect(
        screen.getByText("usage.speedEstimatedValue:90"),
      ).toBeInTheDocument();
      expect(screen.queryByText("usage.detail.firstToken")).toBeNull();
    },
  );
  it("shows Kimi's actual model and first token while keeping the short-output speed threshold", () => {
    renderWith(
      log({
        appType: "kimi",
        providerId: "_kimi_session",
        providerName: "Kimi Code (Session)",
        dataSource: "kimi_session",
        model: "agnes-3.0-flash",
        firstTokenMs: 10061,
        latencyMs: 10228,
        outputTokens: 2,
      }),
    );
    expect(screen.getByText("agnes-3.0-flash")).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.firstTokenEstimated"),
    ).toBeInTheDocument();
    expect(screen.getByText("10.1s")).toBeInTheDocument();
    expect(screen.getByText("10.2s")).toBeInTheDocument();
    expect(
      screen.getByText("usage.detail.speedEstimateTooFew"),
    ).toBeInTheDocument();
  });
  it("explains why short session-log outputs have no estimate", () => {
    renderWith(
      log({
        dataSource: "session_log",
        firstTokenMs: undefined,
        outputTokens: 120,
        latencyMs: 6000,
      }),
    );
    expect(
      screen.getByText("usage.detail.speedEstimateTooFew"),
    ).toBeInTheDocument();
    expect(screen.getByText("6.0s")).toBeInTheDocument();
  });
  it("says session logs have no timing data", () => {
    renderWith(
      log({
        dataSource: "codex_session",
        providerId: "_codex_session",
        providerName: "Codex (Session)",
        appType: "codex",
        firstTokenMs: undefined,
        latencyMs: 0,
      }),
    );
    expect(
      screen.getByText("usage.detail.noTimingSession"),
    ).toBeInTheDocument();
    // 供应商已经叫「会话日志」：不再重复列来源和内部的供应商 ID
    expect(screen.queryByText("usage.detail.source")).not.toBeInTheDocument();
    expect(
      screen.queryByText("usage.detail.providerId"),
    ).not.toBeInTheDocument();
  });
  it("shows the error and a retry button when loading fails", () => {
    const refetch = vi.fn();
    useRequestDetailMock.mockReturnValue({
      data: undefined,
      isLoading: false,
      error: "ambiguous column name: created_at",
      refetch,
    });
    render(<RequestDetailPanel requestId="req_1" onClose={vi.fn()} />);
    expect(screen.getByText("usage.requestLoadFailed")).toBeInTheDocument();
    expect(
      screen.getByText("ambiguous column name: created_at"),
    ).toBeInTheDocument();
    expect(screen.queryByText("usage.requestNotFound")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "common.retry" }));
    expect(refetch).toHaveBeenCalledTimes(1);
  });
  it("says the request is not found only when the query returned nothing", () => {
    useRequestDetailMock.mockReturnValue({
      data: null,
      isLoading: false,
      error: null,
    });
    render(<RequestDetailPanel requestId="req_1" onClose={vi.fn()} />);
    expect(screen.getByText("usage.requestNotFound")).toBeInTheDocument();
    expect(screen.queryByText("usage.requestLoadFailed")).toBeNull();
  });
});
