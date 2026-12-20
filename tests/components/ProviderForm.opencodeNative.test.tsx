import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { http, HttpResponse } from "msw";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
import { createTestQueryClient } from "../utils/testQueryClient";
import { server } from "../msw/server";
import { setLiveProviderIds, setSettings } from "../msw/state";
const toastError = vi.hoisted(() => vi.fn());
vi.mock("sonner", () => ({ toast: { error: toastError, success: vi.fn() } }));
vi.mock("@/components/JsonEditor", () => ({
  default: ({
    value,
    onChange,
  }: {
    value: string;
    onChange: (value: string) => void;
  }) => (
    <textarea
      aria-label="raw-config"
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
  ),
}));
function renderNativeForm(
  config: Record<string, unknown>,
  _native = true,
  providerId = "anthropic",
  liveProviderIds = [providerId],
) {
  setLiveProviderIds("opencode", liveProviderIds);
  const client = createTestQueryClient();
  const onSubmit = vi.fn();
  const view = render(
    <QueryClientProvider client={client}>
      <ProviderForm
        appId="opencode"
        providerId={providerId}
        initialData={{
          name: "Anthropic override",
          settingsConfig: config,
        }}
        submitLabel="save-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
      />
    </QueryClientProvider>,
  );
  return { ...view, client, onSubmit };
}
describe("native OpenCode provider form", () => {
  it("commits the blocked rename when the conflicting row is removed", async () => {
    const view = renderNativeForm(
      {
        package: "@ai-sdk/anthropic",
        models: { a: { name: "Alpha" }, b: { name: "Beta" } },
      },
      false,
      "demo",
      [],
    );
    const input = screen.getByDisplayValue("a");
    fireEvent.change(input, { target: { value: " b " } });
    fireEvent.blur(input);
    expect(input).toHaveAttribute("aria-invalid", "true");
    const row = screen.getByDisplayValue("Beta").parentElement!;
    fireEvent.click(row.querySelector('button[aria-label="common.delete"]')!);
    await waitFor(() => expect(view.client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(view.onSubmit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(view.onSubmit.mock.calls[0][0].settingsConfig).models,
    ).toEqual({ b: { name: "Alpha" } });
  });
  it.each(["opencode", "dsh"] as const)(
    "blocks either rename collision and reopens both %s rows",
    async (appId) => {
      const first = { name: "Alpha", limit: { context: 123 } };
      const second = { name: "Beta", limit: { context: 456 } };
      const config = {
        ...(appId === "opencode"
          ? { package: "@ai-sdk/anthropic" }
          : { kind: "custom", api: "anthropic-messages" }),
        [appId === "opencode" ? "settings" : "options"]: {
          baseURL: "https://example.com",
          apiKey: "test",
        },
        models: { a: first, b: second },
      };
      for (const [from, to] of [
        ["a", "b"],
        ["b", "a"],
      ]) {
        const onSubmit = vi.fn();
        const open = (settingsConfig: Record<string, unknown>) =>
          render(
            <QueryClientProvider client={createTestQueryClient()}>
              <ProviderForm
                appId={appId}
                providerId="demo"
                initialData={{ name: "Demo", settingsConfig }}
                submitLabel="save-provider"
                onSubmit={onSubmit}
                onCancel={vi.fn()}
              />
            </QueryClientProvider>,
          );
        const view = open(config);
        const input = screen.getByDisplayValue(from);
        const save = screen.getByRole("button", { name: "save-provider" });
        fireEvent.change(input, { target: { value: to } });
        fireEvent.blur(input);
        expect(input).toHaveAttribute("aria-invalid", "true");
        fireEvent.click(save);
        if (appId === "opencode")
          await waitFor(() =>
            expect(toastError).toHaveBeenCalledWith("opencode.invalidModelId"),
          );
        else expect(save).toBeDisabled();
        expect(onSubmit).not.toHaveBeenCalled();
        fireEvent.change(input, { target: { value: "unique" } });
        fireEvent.keyDown(input, { key: "Enter" });
        await waitFor(() => expect(save).toBeEnabled());
        fireEvent.click(save);
        await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
        const saved = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
        expect(saved.models).toEqual(
          from === "a"
            ? { unique: first, b: second }
            : { a: first, unique: second },
        );
        view.unmount();
        const reopened = open(saved);
        for (const text of ["Alpha", "Beta", to, "unique"])
          expect(screen.getByDisplayValue(text)).toBeInTheDocument();
        reopened.unmount();
        toastError.mockClear();
      }
    },
  );
  it.each([true, false])(
    "saves a existing Unicode provider ID unchanged (live: %s)",
    async (live) => {
      const providerId = "中文供应商-123";
      const config = {
        package: "@ai-sdk/openai-compatible",
        settings: {
          baseURL: "https://example.com/v1",
          apiKey: "public-test-key",
        },
        models: { model: { name: "Model" } },
      };
      const { client, onSubmit } = renderNativeForm(
        config,
        false,
        providerId,
        live ? [providerId] : [],
      );
      await waitFor(() => expect(client.isFetching()).toBe(0));
      expect(
        screen.queryByText("opencode.providerKeyInvalid"),
      ).not.toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      expect(onSubmit.mock.calls[0][0].providerKey).toBe(providerId);
      expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
        config,
      );
    },
  );
  it("still rejects an invalid replacement for a existing provider ID", async () => {
    const { client, onSubmit } = renderNativeForm(
      {
        package: "@ai-sdk/openai-compatible",
        settings: {
          baseURL: "https://example.com/v1",
          apiKey: "public-test-key",
        },
        models: { model: { name: "Model" } },
      },
      false,
      "中文供应商-123",
      [],
    );
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.change(document.getElementById("opencode-key")!, {
      target: { value: "another--invalid-id" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith("opencode.providerKeyInvalid"),
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });
  beforeEach(() => {
    toastError.mockReset();
    setSettings({ commonConfigConfirmed: true });
    server.use(
      http.post("http://tauri.local/auth_get_status", () =>
        HttpResponse.json({ authenticated: false, accounts: [] }),
      ),
      http.post("http://tauri.local/get_common_config_snippet", () =>
        HttpResponse.json(""),
      ),
    );
  });
  it.each([{}, { models: { alias: { modelID: "upstream" } } }])(
    "saves a package-less built-in override without injecting legacy fields: %j",
    async (config) => {
      const { container, client, onSubmit } = renderNativeForm(config);
      expect(container.querySelector("#opencode-package")).toBeInTheDocument();
      expect(screen.getByText("opencode.nativeConfigHint")).toBeInTheDocument();
      await waitFor(() => expect(client.isFetching()).toBe(0));
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
      const submitted = onSubmit.mock.calls[0][0];
      expect(JSON.parse(submitted.settingsConfig)).toEqual(config);
    },
  );
  it("edits native JSON without applying the package editor", async () => {
    const config = {
      package: "aisdk:@ai-sdk/anthropic",
      settings: { baseURL: "https://native.example", apiKey: "test" },
      headers: { "X-Tenant": "example" },
      body: { metadata: { keep: true } },
      models: {
        model: { variants: [{ id: "low" }, { id: "high" }] },
      },
    };
    const { container, client, onSubmit } = renderNativeForm(config, false);
    expect(container.querySelector("#opencode-package")).toBeInTheDocument();
    const edited = {
      ...config,
      settings: { ...config.settings, baseURL: "https://edited.example" },
    };
    fireEvent.change(screen.getByRole("textbox", { name: "raw-config" }), {
      target: { value: JSON.stringify(edited) },
    });
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
      edited,
    );
  });
  it("exposes the structured editor for a custom V2 provider", () => {
    const { container } = renderNativeForm(
      {
        package: "@ai-sdk/anthropic",
        settings: {},
        models: { model: { name: "Model" } },
      },
      false,
    );
    expect(container.querySelector("#opencode-package")).toBeInTheDocument();
    expect(screen.getByText("opencode.nativeConfigHint")).toBeInTheDocument();
  });
  it("keeps an existing native provider ID even when it contains underscores", async () => {
    const { client, onSubmit } = renderNativeForm({}, true, "custom_provider");
    expect(
      screen.queryByText("opencode.providerKeyInvalid"),
    ).not.toBeInTheDocument();
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(onSubmit.mock.calls[0][0].providerKey).toBe("custom_provider");
  });
  it("keeps a stored V2 override editable after removal from live", async () => {
    const config = {
      package: "@ai-sdk/openai-compatible",
      settings: { apiKey: "edited" },
      models: { model: { modelID: "model" } },
    };
    const { client, onSubmit } = renderNativeForm(
      config,
      true,
      "anthropic",
      [],
    );
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
    expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
      config,
    );
    expect(toastError).not.toHaveBeenCalled();
  });
  it.each([{}, { package: "aisdk:@ai-sdk/anthropic", models: {} }])(
    "requires a package and models for a renamed native ID: %j",
    async (config) => {
      const { client, onSubmit } = renderNativeForm(
        config,
        true,
        "anthropic",
        [],
      );
      await waitFor(() => expect(client.isFetching()).toBe(0));
      fireEvent.change(document.getElementById("opencode-key")!, {
        target: { value: "anthropic-copy" },
      });
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      await waitFor(() =>
        expect(toastError).toHaveBeenCalledWith(
          "opencode.customProviderRequired",
        ),
      );
      expect(onSubmit).not.toHaveBeenCalled();
    },
  );
  it("does not exempt a row that only looks native", async () => {
    // A new ID cannot inherit a built-in definition.
    const { client, onSubmit } = renderNativeForm(
      { settings: { apiKey: "test" } },
      false,
      "opencode-go-copy",
      [],
    );
    await waitFor(() => expect(client.isFetching()).toBe(0));
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() =>
      expect(toastError).toHaveBeenCalledWith(
        "opencode.customProviderRequired",
      ),
    );
    expect(onSubmit).not.toHaveBeenCalled();
  });
  it.each([
    ["custom", true],
    ["other", false],
  ])(
    "reads the definition of a pasted full config under providers.%s",
    async (providerKey, accepted) => {
      setLiveProviderIds("opencode", []);
      const client = createTestQueryClient();
      const onSubmit = vi.fn();
      render(
        <QueryClientProvider client={client}>
          <ProviderForm
            appId="opencode"
            submitLabel="save-provider"
            onSubmit={onSubmit}
            onCancel={vi.fn()}
          />
        </QueryClientProvider>,
      );
      const full = {
        providers: {
          custom: {
            package: "aisdk:@ai-sdk/openai",
            models: { "gpt-5": {} },
          },
        },
      };
      fireEvent.change(screen.getByRole("textbox", { name: "raw-config" }), {
        target: { value: JSON.stringify(full) },
      });
      fireEvent.change(document.getElementById("opencode-key")!, {
        target: { value: providerKey },
      });
      fireEvent.change(document.querySelector('input[name="name"]')!, {
        target: { value: "Custom" },
      });
      await waitFor(() => expect(client.isFetching()).toBe(0));
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      if (accepted) {
        await waitFor(() => expect(onSubmit).toHaveBeenCalledTimes(1));
        expect(JSON.parse(onSubmit.mock.calls[0][0].settingsConfig)).toEqual(
          full,
        );
        expect(toastError).not.toHaveBeenCalled();
      } else {
        await waitFor(() =>
          expect(toastError).toHaveBeenCalledWith("opencode.v2Required"),
        );
        expect(onSubmit).not.toHaveBeenCalled();
      }
    },
  );
});
