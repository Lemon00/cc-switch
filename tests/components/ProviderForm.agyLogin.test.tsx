import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { EditorView } from "@codemirror/view";
import { QueryClientProvider } from "@tanstack/react-query";
import { http, HttpResponse } from "msw";
import { server } from "../msw/server";
import { describe, expect, it, vi } from "vitest";
import { ProviderForm } from "@/components/providers/forms/ProviderForm";
// 在收集阶段加载真实编辑器；迟到的 IPC 响应仍由测试控制，不依赖模块加载耗时。
import "@/components/providers/forms/AgyConfigEditor";
import { toast } from "@/lib/toast";
import * as modelFetch from "@/lib/api/model-fetch";
import { createTestQueryClient } from "../utils/testQueryClient";
vi.mock("@/components/providers/forms/hooks", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/components/providers/forms/hooks")>();
  const signedOut = {
    isAuthenticated: false,
    isStatusSuccess: true,
    accounts: [],
  };
  return {
    ...actual,

    useCodexOauth: () => signedOut,
  };
});
function renderLogin(
  env: Record<string, string> = {},
  appId: "agy" = "agy",
  category: "official" | "custom" | "cloud_provider" = "custom",
  gateway?: Record<string, unknown>,
) {
  const onSubmit = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId={appId}
        providerId="default"
        submitLabel="save-provider"
        onSubmit={onSubmit}
        onCancel={vi.fn()}
        initialData={{
          name: "Imported login",
          category,
          settingsConfig: {
            env,
            gateway,
            liveConfig: {},
            config: { model: { name: "Gemini 3.8 Flash (High)" } },
          },
        }}
      />
    </QueryClientProvider>,
  );
  return onSubmit;
}
function renderDraft() {
  const onEditorBaseChange = vi.fn();
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderForm
        appId="agy"
        modeView="direct"
        submitLabel="save"
        onSubmit={vi.fn()}
        onCancel={vi.fn()}
        onEditorBaseChange={onEditorBaseChange}
      />
    </QueryClientProvider>,
  );
  return onEditorBaseChange;
}

const findEditor = async (name: string) =>
  EditorView.findFromDOM(await screen.findByLabelText(`Antigravity ${name}`))!;
const edit = (view: EditorView, insert: string) =>
  act(() => {
    view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert } });
  });

describe("Antigravity login and API authentication", () => {
  it("ignores an official CLI lookup that finishes after the source changes", async () => {
    let finish!: (models: modelFetch.FetchedModel[]) => void;
    const pending = new Promise<modelFetch.FetchedModel[]>((resolve) => {
      finish = resolve;
    });
    const lookup = vi
      .spyOn(modelFetch, "getAgyModels")
      .mockReturnValueOnce(pending)
      .mockResolvedValueOnce([{ id: "current", ownedBy: null }]);
    const success = vi.spyOn(toast, "success");
    try {
      renderLogin({}, "agy", "official");
      const button = screen.getByRole("button", {
        name: "providerForm.fetchModels",
      });
      fireEvent.click(button);
      expect(button).toBeDisabled();
      edit(
        await findEditor(".env"),
        "GEMINI_API_KEY=fixture\nGOOGLE_GEMINI_BASE_URL=https://other.example",
      );
      await waitFor(() => expect(button).toBeEnabled());
      await act(async () => finish([{ id: "stale", ownedBy: null }]));
      expect(success).not.toHaveBeenCalled();
      fireEvent.click(button);
      await waitFor(() => expect(success).toHaveBeenCalledOnce());
      expect(lookup.mock.calls).toEqual([[], []]);
    } finally {
      lookup.mockRestore();
      success.mockRestore();
    }
  });

  it.each(["custom", "cloud_provider"] as const)(
    "requires the OpenAI endpoint before saving a %s card and accepts a corrected URL",
    async (category) => {
      const submit = renderLogin(
        { GEMINI_API_KEY: "fixture" },
        "agy",
        category,
        {
          wireProtocol: "openai",
        },
      );
      const error = vi.spyOn(toast, "error");
      try {
        const save = screen.getByRole("button", { name: "save-provider" });
        fireEvent.click(save);
        await waitFor(() =>
          expect(error).toHaveBeenCalledWith(
            "providerForm.fetchModelsNeedEndpoint",
          ),
        );
        expect(submit).not.toHaveBeenCalled();
        expect(document.getElementById("baseUrl")).toBeRequired();
        fireEvent.change(document.getElementById("baseUrl")!, {
          target: { value: "https://relay.example/v1" },
        });
        fireEvent.click(save);
        await waitFor(() => expect(submit).toHaveBeenCalledOnce());
        expect(
          JSON.parse(submit.mock.calls[0][0].settingsConfig).env
            .GOOGLE_GEMINI_BASE_URL,
        ).toBe("https://relay.example/v1");
      } finally {
        error.mockRestore();
      }
    },
  );

  it.each([
    ["X-Team", true],
    ["x-team", true],
    ["X-Region", false],
  ] as const)(
    "changes X-Team to %s while the lookup is pending",
    async (next, equivalent) => {
      let resolve!: (value: modelFetch.FetchedModel[]) => void;
      const pending = new Promise<modelFetch.FetchedModel[]>((yes) => {
        resolve = yes;
      });
      const stub = vi
        .spyOn(modelFetch, "fetchModelsForConfig")
        .mockReturnValueOnce(pending);
      try {
        renderLogin(
          {
            GEMINI_API_KEY: "test",
            GOOGLE_GEMINI_BASE_URL: "https://example.test",
          },
          "agy",
          "custom",
          { wireProtocol: "openai", customHeaders: { "X-Team": "one" } },
        );
        const fetch = screen.getByRole("button", {
          name: "providerForm.fetchModels",
        });
        fireEvent.click(fetch);
        expect(fetch).toBeDisabled();
        const header = screen.getByDisplayValue("X-Team");
        fireEvent.change(header, { target: { value: next } });
        fireEvent.blur(header);
        expect(screen.getByDisplayValue(next)).toBeInTheDocument();
        const stillPending = screen
          .getByRole("button", { name: "providerForm.fetchModels" })
          .hasAttribute("disabled");
        await act(async () =>
          resolve([{ id: "gpt-in-progress", ownedBy: null }]),
        );
        const candidateVisible = !!screen.queryByRole("checkbox", {
          name: "gpt-in-progress",
        });
        expect(stillPending).toBe(equivalent);
        expect(candidateVisible).toBe(equivalent);
      } finally {
        stub.mockRestore();
      }
    },
  );
  it("keeps hidden gateway settings intact when saving an official card", async () => {
    const gateway = {
      customHeaders: { "X-First": "one", "x-first": "two", "X-Last": "three" },
      extension: "preserved",
    };
    const save = renderLogin({}, "agy", "official", gateway);
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(JSON.parse(save.mock.calls[0][0].settingsConfig).gateway).toEqual(
      gateway,
    );
  });

  it("passes the saved gateway headers through the model discovery IPC boundary", async () => {
    const seen = vi.fn();
    server.use(
      http.post(
        "http://tauri.local/fetch_models_for_config",
        async ({ request }) => {
          seen(await request.json());
          return HttpResponse.json([{ id: "gemini-fixture", ownedBy: null }]);
        },
      ),
    );
    renderLogin(
      {
        GEMINI_API_KEY: "fixture",
        GOOGLE_GEMINI_BASE_URL: "https://relay.example/v1beta",
      },
      "agy",
      "custom",
      {
        customHeaders: {
          "User-Agent": "test-client/1",
          "X-Team": " a ",
          "x-team": "a",
          Host: "other.test",
        },
      },
    );
    fireEvent.click(
      screen.getByRole("button", { name: "providerForm.fetchModels" }),
    );
    expect(
      await screen.findByRole("checkbox", { name: "gemini-fixture" }),
    ).toBeInTheDocument();
    expect(seen).toHaveBeenCalledWith({
      baseUrl: "https://relay.example/v1beta",
      apiKey: "fixture",
      isFullUrl: false,
      apiFormat: "agy-genai",
      requestHeaders: { "User-Agent": "test-client/1", "X-Team": "a" },
    });
  });

  it("marks the first nonempty ID as default and saves the same model", async () => {
    const submit = renderLogin({ GEMINI_API_KEY: "fixture" }, "agy", "custom", {
      models: ["gemini-a", "gemini-b"],
    });
    const [first, second] = screen.getAllByPlaceholderText("gemini-3.8-flash");
    fireEvent.change(first, { target: { value: " " } });
    expect(second).toHaveAccessibleDescription(
      "provider.form.agy.defaultModel",
    );
    expect(
      screen.queryByRole("button", {
        name: "provider.form.agy.setDefaultModel",
      }),
    ).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(submit).toHaveBeenCalledOnce());
    expect(
      JSON.parse(submit.mock.calls[0][0].settingsConfig).gateway.defaultModel,
    ).toBe("gemini-b");
  });

  it("applies a late projection without resetting the edits made while loading", async () => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const settings = {
      env: {},
      config: {},
      liveConfig: { plugins: ["local"] },
    };
    server.use(
      http.post("http://tauri.local/get_provider_editor_view", async () => {
        await pending;
        return HttpResponse.json({ settings, inactive: [] });
      }),
    );
    const base = renderDraft();
    const key = "GEMINI_API_KEY=fixture";
    const draft = '{"model":{"name":"edited"}}';
    try {
      edit(await findEditor(".env"), key);
      edit(await findEditor("settings.json"), draft);
      expect(screen.queryByLabelText("Antigravity config.json")).toBeNull();
    } finally {
      release();
    }
    const global = await findEditor("config.json");
    expect(JSON.parse(global.state.doc.toString())).toEqual(
      settings.liveConfig,
    );
    expect(base).toHaveBeenLastCalledWith(settings, { env: {}, config: {} });
    expect((await findEditor(".env")).state.doc.toString()).toBe(key);
    expect((await findEditor("settings.json")).state.doc.toString()).toBe(
      draft,
    );
  });

  it("keeps only the card editable without a global config base", async () => {
    const settings = { env: {}, config: {} };
    server.use(
      http.post("http://tauri.local/get_provider_editor_view", () =>
        HttpResponse.json({ settings, inactive: [] }),
      ),
    );
    const base = renderDraft();
    await waitFor(() =>
      expect(base).toHaveBeenLastCalledWith(settings, settings),
    );
    expect((await findEditor("settings.json")).state.readOnly).toBe(false);
    expect(screen.queryByLabelText("Antigravity config.json")).toBeNull();
  });
  it("blocks duplicate gateway IDs and keeps both rows' options after correction", async () => {
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    const add = await screen.findByRole("button", { name: "手动添加" });
    fireEvent.click(add);
    fireEvent.click(add);
    const ids = screen.getAllByPlaceholderText("gemini-3.8-flash");
    const expand = screen.getAllByRole("button", {
      name: "provider.form.agy.modelOptions",
    });
    for (const [index, name] of ["First", "Second"].entries()) {
      fireEvent.change(ids[index], {
        target: { value: index === 0 ? "gemini-a" : " gemini-a " },
      });
      fireEvent.click(expand[index]);
      fireEvent.change(
        screen.getAllByLabelText("provider.form.agy.displayName")[index],
        {
          target: { value: name },
        },
      );
    }
    const save = screen.getByRole("button", { name: "save-provider" });
    const error = vi.spyOn(toast, "error");
    try {
      fireEvent.click(save);
      await waitFor(() =>
        expect(
          error.mock.calls.length + onSubmit.mock.calls.length,
        ).toBeGreaterThan(0),
      );
      expect(onSubmit).not.toHaveBeenCalled();
      expect(error).toHaveBeenCalledWith(expect.stringContaining("gemini-a"));
      fireEvent.change(ids[1], { target: { value: "gemini-b" } });
      fireEvent.click(save);
      await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
      expect(
        JSON.parse(onSubmit.mock.calls[0][0].settingsConfig).gateway,
      ).toMatchObject({
        models: ["gemini-a", "gemini-b"],
        defaultModel: "gemini-a",
        modelOptions: {
          "gemini-a": { displayName: "First" },
          "gemini-b": { displayName: "Second" },
        },
      });
    } finally {
      error.mockRestore();
    }
  });

  it("rechecks both editors before confirming a pending save", async () => {
    const onSubmit = renderLogin();
    for (const file of ["settings.json", "config.json"]) {
      const editor = EditorView.findFromDOM(
        await screen.findByLabelText(`Antigravity ${file}`),
      )!;
      const edit = (insert: string) =>
        act(() => {
          editor.dispatch({
            changes: { from: 0, to: editor.state.doc.length, insert },
          });
        });
      fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
      const confirm = await screen.findByRole("button", { name: "仍要保存" });
      edit("[");
      fireEvent.click(confirm);
      await waitFor(() => expect(confirm).not.toBeInTheDocument());
      expect(onSubmit).not.toHaveBeenCalled();
      edit("{}");
    }
  });
  it("keeps invalid drafts out of submissions and saves the corrected edits together", async () => {
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    const settings = await findEditor("settings.json");
    const global = await findEditor("config.json");
    const save = screen.getByRole("button", { name: "save-provider" });
    const error = vi.spyOn(toast, "error");
    try {
      edit(await findEditor(".env"), "GEMINI_API_KEY=updated-key");
      fireEvent.click(screen.getByRole("button", { name: "手动添加" }));
      fireEvent.change(screen.getByPlaceholderText("gemini-3.8-flash"), {
        target: { value: "gemini-test" },
      });
      for (const editor of [settings, global]) {
        for (const value of ["{", "[]", "null"]) {
          error.mockClear();
          edit(editor, value);
          fireEvent.click(save);
          await waitFor(() => expect(error).toHaveBeenCalled());
          expect(editor.state.doc.toString()).toBe(value);
          expect(onSubmit).not.toHaveBeenCalled();
        }
        edit(editor, '{"updated":true}');
      }
      fireEvent.click(save);
      await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
      expect(
        JSON.parse(onSubmit.mock.calls[0][0].settingsConfig),
      ).toMatchObject({
        env: { GEMINI_API_KEY: "updated-key" },
        gateway: { models: ["gemini-test"], defaultModel: "gemini-test" },
        config: { updated: true },
        liveConfig: { updated: true },
      });
    } finally {
      error.mockRestore();
    }
  });
  it("saves an imported login after changing its model without a missing-key warning", async () => {
    // 导入的登录卡一律是 official（agy_config 导入时设定）
    const onSubmit = renderLogin({}, "agy", "official");
    fireEvent.change(screen.getByDisplayValue("Gemini 3.8 Flash (High)"), {
      target: { value: "Gemini 3.8 Flash (Low)" },
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", { name: "仍要保存" }),
    ).not.toBeInTheDocument();
    const settings = JSON.parse(onSubmit.mock.calls[0][0].settingsConfig);
    expect(settings.config.model.name).toBe("Gemini 3.8 Flash (Low)");
    expect(settings.env.GEMINI_API_KEY).toBeUndefined();
    expect(settings.env.GOOGLE_GEMINI_BASE_URL).toBeUndefined();
  });
  it("saves a Google API key without requiring a custom endpoint", async () => {
    const onSubmit = renderLogin({ GEMINI_API_KEY: "fixture-key" });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledOnce());
    expect(
      screen.queryByRole("button", { name: "仍要保存" }),
    ).not.toBeInTheDocument();
  });
  it("warns when a non-official card has no API key", async () => {
    // 不填 Key 的登录模式就是官方卡，非官方卡必须带 Key
    const onSubmit = renderLogin();
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", { name: "仍要保存" }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });
  it.each(["custom", "cloud_provider"] as const)(
    "blocks a missing %s gateway key until corrected",
    async (category) => {
      const submit = renderLogin(
        { GOOGLE_GEMINI_BASE_URL: "https://relay.example" },
        "agy",
        category,
        { wireProtocol: "openai" },
      );
      const error = vi.spyOn(toast, "error");
      try {
        const save = screen.getByRole("button", { name: "save-provider" });
        fireEvent.click(save);
        await waitFor(() =>
          expect(error).toHaveBeenCalledWith(
            "providerForm.fetchModelsNeedApiKey",
          ),
        );
        expect(submit).not.toHaveBeenCalled();
        fireEvent.change(document.querySelector('input[type="password"]')!, {
          target: { value: "fixture" },
        });
        fireEvent.click(save);
        await waitFor(() => expect(submit).toHaveBeenCalledOnce());
        expect(
          JSON.parse(submit.mock.calls[0][0].settingsConfig).env.GEMINI_API_KEY,
        ).toBe("fixture");
      } finally {
        error.mockRestore();
      }
    },
  );

  it.each([
    { "X-Team": "one", "x-team": "two" },
    { "x-team": "two", "X-Team": "one" },
    { "Bad Name": "a" },
    { "X-Team": "a\nb" },
  ])(
    "blocks invalid gateway headers for lookup and save, then accepts a correction %j",
    async (customHeaders) => {
      const submit = renderLogin(
        { GEMINI_API_KEY: "fixture" },
        "agy",
        "custom",
        { customHeaders },
      );
      const lookup = vi
        .spyOn(modelFetch, "fetchModelsForConfig")
        .mockResolvedValue([]);
      const error = vi.spyOn(toast, "error");
      try {
        const fetch = screen.getByRole("button", {
          name: "providerForm.fetchModels",
        });
        const save = screen.getByRole("button", { name: "save-provider" });
        fireEvent.click(fetch);
        fireEvent.click(save);
        await waitFor(() => expect(error).toHaveBeenCalledTimes(2));
        expect(lookup).not.toHaveBeenCalled();
        expect(submit).not.toHaveBeenCalled();
        fireEvent.click(
          screen.getAllByRole("button", { name: "Remove header" })[0],
        );
        fireEvent.click(
          screen.getByRole("button", { name: "providerForm.fetchModels" }),
        );
        fireEvent.click(save);
        await waitFor(() => expect(submit).toHaveBeenCalledOnce());
        expect(lookup).toHaveBeenCalledOnce();
      } finally {
        error.mockRestore();
        lookup.mockRestore();
      }
    },
  );
});
