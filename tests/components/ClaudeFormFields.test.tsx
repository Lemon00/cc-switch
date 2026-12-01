import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { ComponentProps, PropsWithChildren } from "react";
import { useForm } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ClaudeFormFields } from "@/components/providers/forms/ClaudeFormFields";
import { Form } from "@/components/ui/form";

const modelFetchApiMock = vi.hoisted(() => ({
  fetchCodexOauthModels: vi.fn(),
  fetchModelsForConfig: vi.fn(),
  showFetchModelsError: vi.fn(),
}));

vi.mock("@/lib/api/model-fetch", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api/model-fetch")>();
  return {
    ...actual,
    fetchCodexOauthModels: modelFetchApiMock.fetchCodexOauthModels,
    fetchModelsForConfig: modelFetchApiMock.fetchModelsForConfig,
    showFetchModelsError: modelFetchApiMock.showFetchModelsError,
  };
});

vi.mock("@/components/providers/forms/CodexOAuthSection", () => ({
  CodexOAuthSection: () => <div data-testid="codex-oauth-section" />,
}));
type ClaudeFormFieldsProps = ComponentProps<typeof ClaudeFormFields>;
const FormShell = ({ children }: PropsWithChildren) => {
  const form = useForm();
  return <Form {...form}>{children}</Form>;
};
const renderClaudeForm = (overrides: Partial<ClaudeFormFieldsProps> = {}) => {
  const props: ClaudeFormFieldsProps = {
    shouldShowApiKey: false,
    apiKey: "",
    onApiKeyChange: vi.fn(),
    category: "official",
    shouldShowApiKeyLink: false,
    websiteUrl: "",

    usesOAuth: true,

    isCodexOauthPreset: false,
    isCodexOauthAuthenticated: false,
    selectedCodexAccountId: null,
    onCodexAccountSelect: vi.fn(),
    codexFastMode: false,
    onCodexFastModeChange: vi.fn(),
    templateValueEntries: [],
    templateValues: {},
    templatePresetName: "",
    onTemplateValueChange: vi.fn(),
    shouldShowSpeedTest: false,
    baseUrl: "",
    onBaseUrlChange: vi.fn(),
    isEndpointModalOpen: false,
    onEndpointModalToggle: vi.fn(),
    onCustomEndpointsChange: vi.fn(),
    autoSelect: false,
    onAutoSelectChange: vi.fn(),
    showEndpointTools: true,
    shouldShowModelSelector: true,
    claudeModel: "",
    defaultHaikuModel: "",
    defaultHaikuModelName: "",
    defaultSonnetModel: "claude-sonnet",
    defaultSonnetModelName: "Claude Sonnet",
    defaultOpusModel: "",
    defaultOpusModelName: "",
    defaultFableModel: "",
    defaultFableModelName: "",
    subagentModel: "",
    onModelChange: vi.fn(),
    speedTestEndpoints: [],
    apiFormat: "anthropic",
    onApiFormatChange: vi.fn(),
    reasoningEffort: "auto",
    onReasoningEffortChange: vi.fn(),
    apiKeyField: "ANTHROPIC_AUTH_TOKEN",
    onApiKeyFieldChange: vi.fn(),
    isFullUrl: false,
    onFullUrlChange: vi.fn(),
    customUserAgent: "",
    onCustomUserAgentChange: vi.fn(),
    localProxyHeadersOverride: "",
    onLocalProxyHeadersOverrideChange: vi.fn(),
    localProxyBodyOverride: "",
    onLocalProxyBodyOverrideChange: vi.fn(),
    ...overrides,
  };
  const view = render(
    <FormShell>
      <ClaudeFormFields {...props} />
    </FormShell>,
  );
  return { ...view, props };
};
const renderCodexOauthForm = (overrides: Partial<ClaudeFormFieldsProps> = {}) =>
  renderClaudeForm({
    isCodexOauthPreset: true,
    isCodexOauthAuthenticated: true,
    selectedCodexAccountId: "chatgpt-1",
    ...overrides,
  });
describe("ClaudeFormFields", () => {
  it.each(["resolve", "reject"] as const)(
    "ignores an old model request that %s after changing credentials",
    async (outcome) => {
      let oldResolve!: (models: unknown[]) => void;
      let oldReject!: (error: Error) => void;
      let newResolve!: (models: unknown[]) => void;
      modelFetchApiMock.fetchModelsForConfig
        .mockReturnValueOnce(
          new Promise((resolve, reject) => {
            oldResolve = resolve;
            oldReject = reject;
          }),
        )
        .mockReturnValueOnce(
          new Promise((resolve) => {
            newResolve = resolve;
          }),
        );
      const { props, rerender } = renderClaudeForm({
        usesOAuth: false,
        category: "custom",
        shouldShowApiKey: true,
        apiKey: "first",
        baseUrl: "https://example.test",
        apiFormat: "openai_chat",
      });
      const button = () =>
        screen.getByRole("button", { name: "providerForm.fetchModels" });
      fireEvent.click(button());
      expect(button()).toBeDisabled();
      rerender(
        <FormShell>
          <ClaudeFormFields {...props} apiKey="second" />
        </FormShell>,
      );
      expect(button()).toBeEnabled();
      fireEvent.click(button());
      await act(async () => {
        if (outcome === "resolve") oldResolve([{ id: "stale", ownedBy: null }]);
        else oldReject(new Error("stale error"));
      });
      expect(button()).toBeDisabled();
      expect(modelFetchApiMock.showFetchModelsError).not.toHaveBeenCalled();
      expect(screen.queryByText("stale")).not.toBeInTheDocument();
      await act(async () => newResolve([]));
      expect(button()).toBeEnabled();
    },
  );
  it("ignores a model failure after the editor unmounts", async () => {
    let reject!: (error: Error) => void;
    modelFetchApiMock.fetchModelsForConfig.mockReturnValueOnce(
      new Promise((_, fail) => {
        reject = fail;
      }),
    );
    const { unmount } = renderClaudeForm({
      usesOAuth: false,
      apiKey: "key",
      baseUrl: "https://example.test",
      apiFormat: "openai_chat",
    });
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    unmount();
    await act(async () => reject(new Error("late error")));
    expect(modelFetchApiMock.showFetchModelsError).not.toHaveBeenCalled();
  });
  // #6308: the model display name is free-form text that CJK users type through
  // an IME. #6333 fixed the equivalent Hermes / OpenClaw rows; this editor kept
  // a raw controlled input, so a parent render mid-composition could replace the
  // marked text the platform IME still owns.
  it("keeps model display name composition local until the IME commits", () => {
    const onModelChange = vi.fn();
    const { props, rerender } = renderClaudeForm({ onModelChange });
    const displayNameInput = screen.getByDisplayValue("Claude Sonnet");

    fireEvent.compositionStart(displayNameInput);
    fireEvent.change(displayNameInput, { target: { value: "深度求索 V4" } });

    expect(displayNameInput).toHaveValue("深度求索 V4");
    expect(onModelChange).not.toHaveBeenCalled();

    rerender(
      <FormShell>
        <ClaudeFormFields {...props} />
      </FormShell>,
    );
    expect(displayNameInput).toHaveValue("深度求索 V4");

    fireEvent.compositionEnd(displayNameInput, {
      data: "深度求索 V4",
      target: { value: "深度求索 V4" },
    });

    expect(onModelChange).toHaveBeenCalledTimes(1);
    expect(onModelChange).toHaveBeenCalledWith(
      "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME",
      "深度求索 V4",
    );
  });

  beforeEach(() => {
    modelFetchApiMock.fetchCodexOauthModels.mockResolvedValue([]);
    modelFetchApiMock.fetchModelsForConfig.mockResolvedValue([]);
  });

  it.each(["classic", "stack"] as const)(
    "%s 布局只在转成 OpenAI 格式时显示思考档位",
    (variant) => {
      const { unmount } = renderClaudeForm({
        variant,

        apiFormat: "openai_chat",
      });
      expect(screen.getByRole("combobox", { name: "思考档位" })).toBeVisible();
      unmount();
      renderClaudeForm({
        variant,

        apiFormat: "anthropic",
      });
      expect(screen.queryByRole("combobox", { name: "思考档位" })).toBeNull();
    },
  );

  it("不会在 Codex OAuth 表单打开时自动获取模型列表", () => {
    renderCodexOauthForm();
    expect(modelFetchApiMock.fetchCodexOauthModels).not.toHaveBeenCalled();
  });
  it("点击获取模型列表后才请求当前 Codex OAuth 账号的模型", async () => {
    renderCodexOauthForm();
    fireEvent.click(
      screen.getByRole("button", {
        name: "providerForm.fetchModels",
      }),
    );
    await waitFor(() => {
      expect(modelFetchApiMock.fetchCodexOauthModels).toHaveBeenCalledWith(
        "chatgpt-1",
      );
    });
  });
  it("DeepSeek 使用当前 Key 拉取预设的对话模型", async () => {
    Element.prototype.scrollIntoView ??= vi.fn();
    const onModelChange = vi.fn();
    modelFetchApiMock.fetchModelsForConfig.mockResolvedValueOnce([
      { id: "chat-model-a" },
      { id: "chat-model-b" },
    ]);
    renderClaudeForm({
      usesOAuth: false,
      category: "aggregator",
      shouldShowApiKey: true,
      apiKey: "test-key",
      baseUrl: "https://api.deepseek.com/anthropic",
      defaultSonnetModel: "",
      defaultSonnetModelName: "",
      onModelChange,
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: "providerForm.advancedOptionsToggle",
      }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await waitFor(() => {
      expect(modelFetchApiMock.fetchModelsForConfig).toHaveBeenCalledWith(
        "https://api.deepseek.com/anthropic",
        "test-key",
        false,
        "https://api.deepseek.com/models",
        "",
        { apiFormat: undefined, requestHeaders: undefined },
      );
    });
    fireEvent.click(screen.getAllByRole("button", { name: "Select model" })[0]);
    fireEvent.click(screen.getByText("chat-model-b"));
    expect(onModelChange).toHaveBeenCalledWith(
      "ANTHROPIC_DEFAULT_SONNET_MODEL",
      "chat-model-b",
    );
  });
  it("Gemini Native 拉取模型时用 Google 的 API Key 头", async () => {
    modelFetchApiMock.fetchModelsForConfig.mockResolvedValueOnce([]);
    renderClaudeForm({
      usesOAuth: false,
      category: "custom",
      shouldShowApiKey: true,
      apiKey: "AIza-test",
      baseUrl: "https://generativelanguage.googleapis.com",
      apiFormat: "gemini_native",
    });
    // 非 Anthropic 格式的高级选项默认展开，直接点获取模型
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    await waitFor(() => {
      expect(modelFetchApiMock.fetchModelsForConfig).toHaveBeenCalledWith(
        "https://generativelanguage.googleapis.com",
        "AIza-test",
        false,
        undefined,
        "",
        { apiFormat: "google-generative-ai", requestHeaders: undefined },
      );
    });
  });
  it("一键设置会同时写入 Subagent 模型", () => {
    const onModelChange = vi.fn();
    renderClaudeForm({
      claudeModel: "shared-model[1M]",
      defaultSonnetModel: "",
      defaultSonnetModelName: "",
      onModelChange,
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: "一键设置",
      }),
    );
    expect(onModelChange).toHaveBeenCalledWith(
      "CLAUDE_CODE_SUBAGENT_MODEL",
      "shared-model[1M]",
    );
  });
  it("Haiku 行也能勾 1M：勾选状态即模型名的 [1M] 后缀", () => {
    const onModelChange = vi.fn();
    renderClaudeForm({
      usesOAuth: false,
      defaultHaikuModel: "glm-5.3-flash[1M]",
      defaultHaikuModelName: "",
      onModelChange,
    });
    const haikuRow = screen.getByText("Haiku").parentElement!;
    expect(within(haikuRow).getByDisplayValue("glm-5.3-flash")).toBeTruthy();
    const checkbox = within(haikuRow).getByRole("checkbox");
    expect(checkbox).toBeChecked();
    fireEvent.click(checkbox);
    expect(onModelChange).toHaveBeenCalledWith(
      "ANTHROPIC_DEFAULT_HAIKU_MODEL",
      "glm-5.3-flash",
    );
  });
});
