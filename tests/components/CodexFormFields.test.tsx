import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { ComponentProps, PropsWithChildren } from "react";
import { useState } from "react";
import { useForm } from "react-hook-form";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import userEvent from "@testing-library/user-event";
import { CodexFormFields } from "@/components/providers/forms/CodexFormFields";
import { normalizeCodexChatReasoningForSave } from "@/components/providers/forms/helpers/codexFormSave";
import { Form } from "@/components/ui/form";
import type { FetchedModel } from "@/lib/api/model-fetch";
import type { CodexChatReasoning } from "@/types";
const modelFetchApiMock = vi.hoisted(() => ({
  fetchModelsForConfig: vi.fn(),

  modelFetchRequestHeaders: vi.fn(),
  showFetchModelsError: vi.fn(),
}));
vi.mock("@/lib/api/model-fetch", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/model-fetch")>()),
  fetchModelsForConfig: modelFetchApiMock.fetchModelsForConfig,

  modelFetchRequestHeaders: modelFetchApiMock.modelFetchRequestHeaders,
  showFetchModelsError: modelFetchApiMock.showFetchModelsError,
}));
// Model metadata filling is unrelated to request identity and reasoning controls.
vi.mock("@/hooks/useModelMetadataFill", () => ({
  useModelMetadataFill: () => () => {},
}));
type CodexFormFieldsProps = ComponentProps<typeof CodexFormFields>;
const FormShell = ({ children }: PropsWithChildren) => {
  const form = useForm();
  return <Form {...form}>{children}</Form>;
};
// RTL's default whitespace normalizer collapses the multi-line placeholder,
// so query by a distinctive fragment instead of the exact string.
const HEADERS_PLACEHOLDER = /X-Provider/;
// The harness owns the headers override state so editing the textarea
// reproduces the exact user flow: an existing header override is changed
// while Base URL / API Key stay untouched.
const INITIAL_HEADERS_OVERRIDE = '{"X-Tenant": "tenant-1"}';
function baseCodexProps(): CodexFormFieldsProps {
  return {
    codexApiKey: "sk-test",
    onApiKeyChange: vi.fn(),
    category: "third_party",
    shouldShowApiKeyLink: false,
    websiteUrl: "",
    codexBaseUrl: "https://api.example.com",
    onBaseUrlChange: vi.fn(),
    isFullUrl: false,
    onFullUrlChange: vi.fn(),
    isEndpointModalOpen: false,
    onEndpointModalToggle: vi.fn(),
    autoSelect: false,
    onAutoSelectChange: vi.fn(),
    codexModel: "",
    onModelChange: vi.fn(),
    apiFormat: "openai_responses",
    onApiFormatChange: vi.fn(),
    anthropicAuthField: "ANTHROPIC_AUTH_TOKEN",
    onAnthropicAuthFieldChange: vi.fn(),
    impersonateClaudeCode: false,
    onImpersonateClaudeCodeChange: vi.fn(),
    maxOutputTokens: "",
    onMaxOutputTokensChange: vi.fn(),
    promptCacheRouting: "auto",
    onPromptCacheRoutingChange: vi.fn(),
    speedTestEndpoints: [],
    customUserAgent: "",
    onCustomUserAgentChange: vi.fn(),
    localProxyHeadersOverride: "",
    onLocalProxyHeadersOverrideChange: vi.fn(),
    localProxyBodyOverride: "",
    onLocalProxyBodyOverrideChange: vi.fn(),
    shouldShowSpeedTest: true,
  };
}
function renderCodexForm() {
  const baseProps = baseCodexProps();
  function Harness() {
    const [headersOverride, setHeadersOverride] = useState(
      INITIAL_HEADERS_OVERRIDE,
    );
    return (
      <FormShell>
        <CodexFormFields
          {...baseProps}
          localProxyHeadersOverride={headersOverride}
          onLocalProxyHeadersOverrideChange={setHeadersOverride}
        />
      </FormShell>
    );
  }
  return render(<Harness />);
}
function renderReasoningForm(initial?: CodexChatReasoning) {
  function Harness() {
    const [reasoning, setReasoning] = useState<CodexChatReasoning>(
      initial ?? {
        supportsThinking: true,
        supportsEffort: true,
        thinkingParam: "thinking",
        effortParam: "reasoning_effort",
        effortValueMode: "passthrough",
        outputFormat: "auto",
      },
    );
    return (
      <FormShell>
        <output data-testid="reasoning-state">
          {JSON.stringify(reasoning)}
        </output>
        <CodexFormFields
          {...baseCodexProps()}
          apiFormat="openai_chat"
          codexChatReasoning={reasoning}
          onCodexChatReasoningChange={setReasoning}
        />
      </FormShell>
    );
  }
  return render(<Harness />);
}
function savedReasoning(): CodexChatReasoning {
  return JSON.parse(
    JSON.stringify(
      normalizeCodexChatReasoningForSave(
        JSON.parse(screen.getByTestId("reasoning-state").textContent!),
      ),
    ),
  );
}
async function fetchAndSettleModels(models: FetchedModel[]) {
  modelFetchApiMock.fetchModelsForConfig.mockResolvedValueOnce(models);
  fireEvent.click(
    screen.getByRole("button", { name: "providerForm.fetchModels" }),
  );
  await waitFor(() => {
    expect(modelFetchApiMock.fetchModelsForConfig).toHaveBeenCalled();
  });
  return screen.findByRole("button", { name: "Select model" });
}
function changeHeadersOverride(value: string) {
  fireEvent.change(screen.getByPlaceholderText(HEADERS_PLACEHOLDER), {
    target: { value },
  });
}
describe("CodexFormFields model fetch identity", () => {
  beforeEach(() => {
    modelFetchApiMock.fetchModelsForConfig.mockReset();
    modelFetchApiMock.showFetchModelsError.mockReset();
  });
  it("修改 Header 覆盖后清空已取到的模型列表", async () => {
    renderCodexForm();
    // Header 覆盖已有初值，高级区自动展开，textarea 可直接编辑
    await fetchAndSettleModels([{ id: "model-a", ownedBy: "vendor" }]);
    expect(
      screen.getByRole("button", { name: "Select model" }),
    ).toBeInTheDocument();
    changeHeadersOverride('{"X-Tenant": "tenant-2"}');
    await waitFor(() => {
      expect(screen.queryByRole("button", { name: "Select model" })).toBeNull();
    });
  });
  it("Header 覆盖在途变更后丢弃旧请求返回的模型", async () => {
    renderCodexForm();
    let resolveFetch!: (models: FetchedModel[]) => void;
    modelFetchApiMock.fetchModelsForConfig.mockImplementationOnce(
      () =>
        new Promise<FetchedModel[]>((resolve) => {
          resolveFetch = resolve;
        }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await waitFor(() => {
      expect(modelFetchApiMock.fetchModelsForConfig).toHaveBeenCalled();
    });
    changeHeadersOverride('{"X-Tenant": "tenant-2"}');
    // 旧身份的响应此时才落地。先正向等待响应链走完（按钮恢复可用），
    // 再断言模型未上榜——否则否定断言会在响应落地前抢先通过。
    resolveFetch([{ id: "stale-model", ownedBy: "vendor" }]);
    const fetchButton = screen.getByRole("button", {
      name: "providerForm.fetchModels",
    });
    await waitFor(() => {
      expect(fetchButton).toBeEnabled();
    });
    expect(screen.queryByRole("button", { name: "Select model" })).toBeNull();
  });
});
describe("CodexFormFields reasoning effort", () => {
  const scrollIntoView = Object.getOwnPropertyDescriptor(
    Element.prototype,
    "scrollIntoView",
  );
  beforeEach(() => {
    // Radix scrolls the selected option into view; jsdom has no layout API.
    Object.defineProperty(Element.prototype, "scrollIntoView", {
      configurable: true,
      value: vi.fn(),
    });
  });
  afterEach(() => {
    if (scrollIntoView)
      Object.defineProperty(
        Element.prototype,
        "scrollIntoView",
        scrollIntoView,
      );
    else Reflect.deleteProperty(Element.prototype, "scrollIntoView");
  });
  it.each([{}, { supportsThinking: false, supportsEffort: false }])(
    "#8970: enables effort independently from %j and survives reopening",
    (initial) => {
      const view = renderReasoningForm(initial);
      fireEvent.click(screen.getByRole("button", { name: "高级选项" }));
      fireEvent.click(screen.getByRole("switch", { name: "支持思考等级" }));
      const saved = savedReasoning();
      expect(saved).toMatchObject({
        supportsThinking: false,
        thinkingParam: "none",
        supportsEffort: true,
        effortParam: "reasoning_effort",
      });
      expect(
        screen.getByRole("switch", { name: "支持思考模式" }),
      ).toHaveAttribute("aria-checked", "false");
      view.unmount();
      renderReasoningForm(saved);
      expect(
        screen.getByRole("switch", { name: "支持思考模式" }),
      ).toHaveAttribute("aria-checked", "false");
      expect(
        screen.getByRole("switch", { name: "支持思考等级" }),
      ).toHaveAttribute("aria-checked", "true");
    },
  );
  it.each(["thinking", "enable_thinking", "reasoning_split"] as const)(
    "restores %s after disabling, saving and reopening",
    (thinkingParam) => {
      const view = renderReasoningForm({
        supportsThinking: true,
        supportsEffort: true,
        thinkingParam,
      });
      fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
      expect(
        screen.getByRole("combobox", { name: "思考开关字段" }),
      ).toHaveTextContent("不发送");
      const saved = savedReasoning();
      expect(saved).toMatchObject({
        supportsThinking: false,
        thinkingParam,
        supportsEffort: true,
      });
      view.unmount();
      renderReasoningForm(saved);
      expect(
        screen.getByRole("switch", { name: "支持思考模式" }),
      ).toHaveAttribute("aria-checked", "false");
      fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
      expect(savedReasoning()).toMatchObject({
        supportsThinking: true,
        thinkingParam,
        supportsEffort: true,
      });
      expect(
        screen.getByRole("combobox", { name: "思考开关字段" }),
      ).toHaveTextContent(thinkingParam);
    },
  );
  it("selects each dialect and none without disabling effort", async () => {
    const user = userEvent.setup();
    renderReasoningForm({
      supportsThinking: false,
      supportsEffort: true,
      thinkingParam: "none",
    });
    for (const thinkingParam of [
      "thinking",
      "enable_thinking",
      "reasoning_split",
    ] as const) {
      await user.click(screen.getByRole("combobox", { name: "思考开关字段" }));
      await user.click(
        await screen.findByRole("option", { name: thinkingParam }),
      );
      expect(savedReasoning()).toMatchObject({
        supportsThinking: true,
        supportsEffort: true,
        thinkingParam,
      });
    }
    await user.click(screen.getByRole("combobox", { name: "思考开关字段" }));
    await user.click(await screen.findByRole("option", { name: "不发送" }));
    expect(savedReasoning()).toMatchObject({
      supportsThinking: false,
      supportsEffort: true,
      thinkingParam: "reasoning_split",
    });
    expect(
      screen.getByRole("switch", { name: "支持思考模式" }),
    ).toHaveAttribute("aria-checked", "false");
    fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
    expect(
      screen.getByRole("combobox", { name: "思考开关字段" }),
    ).toHaveTextContent("reasoning_split");
  });
  it("keeps legacy thinking enabled when saving or turning effort off", () => {
    renderReasoningForm({ supportsEffort: true });
    expect(
      screen.getByRole("switch", { name: "支持思考模式" }),
    ).toHaveAttribute("aria-checked", "true");
    expect(savedReasoning()).toMatchObject({
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "thinking",
    });
    fireEvent.click(screen.getByRole("switch", { name: "支持思考等级" }));
    expect(savedReasoning()).toMatchObject({
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "thinking",
    });
  });
  it("displays legacy none as disabled and can explicitly enable thinking", () => {
    renderReasoningForm({
      supportsThinking: true,
      supportsEffort: true,
      thinkingParam: "none",
    });
    expect(
      screen.getByRole("switch", { name: "支持思考模式" }),
    ).toHaveAttribute("aria-checked", "false");
    expect(
      screen.getByRole("combobox", { name: "思考开关字段" }),
    ).toHaveTextContent("不发送");
    fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
    expect(savedReasoning()).toMatchObject({
      supportsThinking: true,
      thinkingParam: "thinking",
    });
  });
  it("retains the dialect with both switches off across save and reopen", () => {
    const view = renderReasoningForm({
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "enable_thinking",
    });
    fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
    const saved = savedReasoning();
    expect(saved).toMatchObject({
      supportsThinking: false,
      supportsEffort: false,
      thinkingParam: "enable_thinking",
    });
    expect(
      screen.queryByRole("combobox", { name: "思考开关字段" }),
    ).not.toBeInTheDocument();
    view.unmount();
    renderReasoningForm(saved);
    fireEvent.click(screen.getByRole("button", { name: "高级选项" }));
    fireEvent.click(screen.getByRole("switch", { name: "支持思考模式" }));
    expect(savedReasoning()).toMatchObject({
      supportsThinking: true,
      supportsEffort: false,
      thinkingParam: "enable_thinking",
    });
  });
  it("restores the default parameter after effort support is disabled and re-enabled", () => {
    renderReasoningForm();
    const toggle = screen.getByRole("switch", {
      name: "支持思考等级",
    });
    fireEvent.click(toggle);
    expect(screen.getByTestId("reasoning-state")).toHaveTextContent(
      '"supportsEffort":false',
    );
    expect(screen.getByTestId("reasoning-state")).toHaveTextContent(
      '"effortParam":"none"',
    );
    fireEvent.click(toggle);
    expect(screen.getByTestId("reasoning-state")).toHaveTextContent(
      '"supportsEffort":true',
    );
    expect(screen.getByTestId("reasoning-state")).toHaveTextContent(
      '"effortParam":"reasoning_effort"',
    );
  });
});
