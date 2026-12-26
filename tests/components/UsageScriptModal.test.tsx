import type { ReactNode } from "react";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import UsageScriptModal from "@/components/UsageScriptModal";
import type { Provider, UsageScript, UsageResult } from "@/types";
import { usageApi } from "@/lib/api";
import { usageKeys } from "@/lib/query/usage";
vi.mock("@/components/common/FullScreenPanel", () => ({
  FullScreenPanel: ({
    isOpen,
    children,
    footer,
  }: {
    isOpen: boolean;
    children: ReactNode;
    footer?: ReactNode;
  }) =>
    isOpen ? (
      <div>
        <div>{children}</div>
        <div>{footer}</div>
      </div>
    ) : null,
}));
vi.mock("@/components/JsonEditor", () => ({
  default: ({ value }: { value: string }) => (
    <textarea data-testid="usage-script-code" value={value} readOnly />
  ),
}));
const provider: Provider = {
  id: "sub2api-site",
  name: "Example Sub2API",
  settingsConfig: {
    env: {
      ANTHROPIC_BASE_URL: "https://api.example.com",
      ANTHROPIC_AUTH_TOKEN: "sk-test",
    },
  },
  meta: {
    usage_script: {
      enabled: true,
      language: "javascript",
      code: "({ request: { url: '' }, extractor: function () { return {}; } })",
    },
  },
};
function renderModal(
  onSave: (script: UsageScript) => void,
  usageScript?: UsageScript,
) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const onClose = vi.fn();
  const view = render(
    <QueryClientProvider client={client}>
      <UsageScriptModal
        provider={
          usageScript
            ? { ...provider, meta: { usage_script: usageScript } }
            : provider
        }
        appId="claude"
        isOpen
        onClose={onClose}
        onSave={onSave}
      />
    </QueryClientProvider>,
  );
  return { client, onClose, ...view };
}
describe("UsageScriptModal draft isolation", () => {
  it("keeps a failed save open with its draft and closes only on successful retry", async () => {
    let finish!: (ok: boolean) => void;
    const onSave = vi
      .fn()
      .mockImplementationOnce(
        () =>
          new Promise<boolean>((resolve) => {
            finish = resolve;
          }),
      )
      .mockResolvedValueOnce(true);
    const { onClose } = renderModal(onSave);
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateSub2API" }),
    );
    const save = screen.getByRole("button", { name: "usageScript.saveConfig" });
    await userEvent.click(save);
    expect(save).toBeDisabled();
    const general = screen.getByRole("button", {
      name: "usageScript.templateGeneral",
    });
    await userEvent.click(general);
    expect(screen.getByTestId("usage-script-code")).toHaveValue(
      onSave.mock.calls[0][0].code,
    );
    expect(screen.getByLabelText(/API Key/)).toBeDisabled();
    expect(screen.getByRole("switch")).toBeDisabled();
    expect(onClose).not.toHaveBeenCalled();
    await act(async () => finish(false));
    expect(onClose).not.toHaveBeenCalled();
    expect(save).toBeEnabled();
    expect(general).toBeEnabled();
    await userEvent.click(save);
    expect(onSave.mock.calls[1][0]).toEqual(onSave.mock.calls[0][0]);
    expect(onSave.mock.calls[1][0].templateType).toBe("sub2api");
    expect(onClose).toHaveBeenCalledOnce();
  });
  it.each(["cancel", "switch", "save"])(
    "does not publish a late draft result after %s",
    async (action) => {
      let finish!: (result: UsageResult) => void;
      const test = vi.spyOn(usageApi, "testScript").mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      );
      try {
        const { client, onClose, unmount, rerender } = renderModal(
          vi.fn().mockResolvedValue(true),
        );
        const key = usageKeys.script(provider.id, "claude");
        const saved = { success: true, data: [{ remaining: 20 }] };
        client.setQueryData(key, saved);
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.templateSub2API" }),
        );
        await userEvent.click(
          screen.getByRole("button", { name: "usageScript.testScript" }),
        );
        expect(test).toHaveBeenCalledOnce();
        if (action === "cancel") {
          await userEvent.click(
            screen.getByRole("button", { name: "common.cancel" }),
          );
          expect(onClose).toHaveBeenCalledOnce();
          unmount();
        } else if (action === "switch") {
          rerender(
            <QueryClientProvider client={client}>
              <UsageScriptModal
                provider={{ ...provider, id: "other" }}
                appId="claude"
                isOpen
                onClose={onClose}
                onSave={vi.fn()}
              />
            </QueryClientProvider>,
          );
        } else {
          await userEvent.click(
            screen.getByRole("button", { name: "usageScript.templateGeneral" }),
          );
          await userEvent.click(
            screen.getByRole("button", { name: "usageScript.saveConfig" }),
          );
          expect(onClose).toHaveBeenCalledOnce();
        }
        await act(async () =>
          finish({ success: true, data: [{ remaining: 999 }] }),
        );
        expect(client.getQueryData(key)).toEqual(saved);
        expect(
          client.getQueryData(usageKeys.script("other", "claude")),
        ).toBeUndefined();
      } finally {
        test.mockRestore();
      }
    },
  );
});
describe("UsageScriptModal Sub2API template", () => {
  it("fills the /v1/usage script and saves it as the sub2api template", async () => {
    const onSave = vi.fn();
    renderModal(onSave);
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateSub2API" }),
    );
    const code = (
      screen.getByTestId("usage-script-code") as HTMLTextAreaElement
    ).value;
    expect(code).toContain('+ "/v1/usage"');
    expect(code).toContain("Bearer {{apiKey}}");
    // 与通用模板一样只用 API Key 和地址，不显示访问令牌、用户 ID
    expect(screen.getByLabelText(/API Key/)).toBeInTheDocument();
    expect(
      screen.queryByLabelText("usageScript.accessToken"),
    ).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api", code }),
    );
  });
  it("reopens a script saved with the sub2api template as that template", async () => {
    const onSave = vi.fn();
    renderModal(onSave, {
      ...provider.meta!.usage_script!,
      templateType: "sub2api",
    });
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({ templateType: "sub2api" }),
    );
  });
});
describe("UsageScriptModal general template", () => {
  it("preserves an explicit inactive account status", async () => {
    renderModal(vi.fn());
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateGeneral" }),
    );
    const code = (
      screen.getByTestId("usage-script-code") as HTMLTextAreaElement
    ).value;
    const script = new Function(`return ${code}`)() as {
      extractor: (response: { is_active?: boolean; balance: number }) => {
        isValid: boolean;
      };
    };
    expect(script.extractor({ is_active: false, balance: 0 }).isValid).toBe(
      false,
    );
    expect(script.extractor({ balance: 0 }).isValid).toBe(true);
  });
});
describe("UsageScriptModal official subscription hint", () => {
  // agy 的额度靠它自己的 /usage 命令查，不读登录凭据
  it("explains Antigravity's quota check instead of reading OAuth credentials", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "agy-official",
            name: "Google Official",
            category: "official",
            settingsConfig: { env: {}, config: {} },
            meta: {
              usage_script: {
                enabled: true,
                language: "javascript",
                code: "",
                templateType: "official_subscription",
              },
            },
          }}
          appId="agy"
          isOpen
          onClose={() => {}}
          onSave={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(
      screen.getByText("usageScript.officialSubscriptionHintAgy"),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("usageScript.officialSubscriptionHint"),
    ).not.toBeInTheDocument();
  });
});
describe("UsageScriptModal Claude official card bound to an account", () => {
  // 卡片和托盘在没保存开关时默认查这个号的额度，配置页也要显示为已开
  it("shows usage enabled by default when nothing was saved", async () => {
    const onSave = vi.fn();
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "claude-bound",
            name: "Claude Official",
            category: "official",
            settingsConfig: { env: {} },
            meta: {
              authBinding: {
                source: "managed_account",
                authProvider: "claude_official",
                accountId: "acct-1",
              },
            },
          }}
          appId="claude"
          isOpen
          onClose={() => {}}
          onSave={onSave}
        />
      </QueryClientProvider>,
    );
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.saveConfig" }),
    );
    expect(onSave).toHaveBeenCalledWith(
      expect.objectContaining({
        enabled: true,
        templateType: "official_subscription",
      }),
    );
  });
});

describe("UsageScriptModal DeepSeek Harness credentials", () => {
  const dshProvider: Provider = {
    id: "deepseek-dsh",
    name: "DeepSeek",
    settingsConfig: {
      api: "openai-completions",
      options: {
        baseURL: "https://api.deepseek.com/v1/",
        apiKey: "sk-test-dsh",
      },
      models: {},
    },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
      },
    },
  };
  function renderDshModal() {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={dshProvider}
          appId="dsh"
          isOpen
          onClose={() => {}}
          onSave={() => {}}
        />
      </QueryClientProvider>,
    );
  }
  it("detects the official balance template from the DSH provider endpoint", () => {
    renderDshModal();
    expect(screen.getByText("usageScript.balanceHint")).toBeInTheDocument();
    expect(screen.queryByTestId("usage-script-code")).not.toBeInTheDocument();
  });
  it("passes the saved DSH key and normalized endpoint to the balance test", async () => {
    const { subscriptionApi } = await import("@/lib/api/subscription");
    const getBalance = vi
      .spyOn(subscriptionApi, "getBalance")
      .mockResolvedValue({
        success: true,
        data: [{ isValid: true, remaining: 1, unit: "CNY" }],
      });
    try {
      renderDshModal();
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.templateBalance" }),
      );
      await userEvent.click(
        screen.getByRole("button", { name: "usageScript.testScript" }),
      );
      expect(getBalance).toHaveBeenCalledWith(
        "https://api.deepseek.com/v1",
        "sk-test-dsh",
      );
    } finally {
      getBalance.mockRestore();
    }
  });
  it("shows inherited DSH credentials in the custom template variables", async () => {
    renderDshModal();
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateCustom" }),
    );
    expect(screen.getByText("https://api.deepseek.com/v1")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "apiKeyInput.show" }),
    );
    expect(screen.getByText("sk-test-dsh")).toBeInTheDocument();
  });
});

describe("UsageScriptModal OpenCode credentials", () => {
  it("reads credentials from the stored provider in a full OpenCode config", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <UsageScriptModal
          provider={{
            id: "custom",
            name: "Custom OpenCode",
            settingsConfig: {
              $schema: "https://opencode.ai/config.json",
              providers: {
                custom: {
                  package: "aisdk:@ai-sdk/openai-compatible",
                  settings: {
                    baseURL: "https://example.com/v1/",
                    apiKey: "open-code-key",
                  },
                  models: { model: { name: "Model" } },
                },
              },
            },
            meta: {
              usage_script: {
                enabled: true,
                language: "javascript",
                code: "",
              },
            },
          }}
          appId="opencode"
          isOpen
          onClose={() => {}}
          onSave={vi.fn()}
        />
      </QueryClientProvider>,
    );
    await userEvent.click(
      screen.getByRole("button", { name: "usageScript.templateCustom" }),
    );
    expect(screen.getByText("https://example.com/v1")).toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "apiKeyInput.show" }),
    );
    expect(screen.getByText("open-code-key")).toBeInTheDocument();
  });
});
