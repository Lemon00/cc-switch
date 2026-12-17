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
  category: "official" | "custom" = "custom",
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
  it("still warns when a custom endpoint has no API key", async () => {
    const onSubmit = renderLogin({
      GOOGLE_GEMINI_BASE_URL: "https://relay.example",
    });
    fireEvent.click(screen.getByRole("button", { name: "save-provider" }));
    expect(
      await screen.findByRole("button", { name: "仍要保存" }),
    ).toBeInTheDocument();
    expect(onSubmit).not.toHaveBeenCalled();
  });
});
