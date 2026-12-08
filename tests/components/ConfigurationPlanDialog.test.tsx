import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ConfigurationPlanDialog } from "@/components/diagnostics/ConfigurationPlanDialog";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import messages from "../fixtures/reliability-messages.json";
import type {
  ConfigurationAction,
  ConfigurationPlan,
  OperationReport,
} from "@/lib/api/reliability";

const api = vi.hoisted(() => ({ preview: vi.fn(), apply: vi.fn() }));
vi.mock("@/lib/api/reliability", () => ({ reliabilityApi: api }));
const claude: ConfigurationAction = {
  kind: "provider",
  app: "claude",
  providerId: "a",
};
const codex: ConfigurationAction = {
  kind: "provider",
  app: "codex",
  providerId: "b",
};
const plan = (action: ConfigurationAction): ConfigurationPlan => ({
  schemaVersion: 1,
  revision: action.app,
  action,
  files: [`${action.app}/config`],
  fields: ["owned fields"],
  effects: ["Preserve other fields"],
});
function deferred<Value>() {
  let resolve!: (value: Value) => void;
  const promise = new Promise<Value>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const applied = vi.fn();
  const view = (action: ConfigurationAction | null) => (
    <QueryClientProvider client={client}>
      <ConfigurationPlanDialog
        action={action}
        onClose={vi.fn()}
        onApplied={applied}
      />
    </QueryClientProvider>
  );
  const result = render(view(claude));
  return {
    ...result,
    applied,
    client,
    change: (action: ConfigurationAction | null) =>
      result.rerender(view(action)),
  };
}
describe("configuration plans", () => {
  it("translates the actual core preview and never reports a remembered selection as applied", async () => {
    api.preview.mockResolvedValue({
      ...plan(claude),
      fields: [messages.field],
      effects: [messages.remember],
    });
    api.apply.mockResolvedValue({
      schemaVersion: 1,
      status: "deferred",
      steps: [{ resource: "verification", status: "remembered", detail: null }],
      safetyBackup: null,
      recoveryAvailable: false,
    });
    const view = setup();
    await screen.findByText(en.reliability.messages.effect.remember);
    expect(
      screen.getByText(en.reliability.messages.field.claude_protocol),
    ).toBeVisible();
    expect(screen.queryByText(messages.remember.text)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Apply changes" }));
    await screen.findByText(en.reliability.result.deferred);
    expect(screen.getByRole("status")).toHaveTextContent(
      en.reliability.step.remembered,
    );
    expect(screen.queryByText("Operation succeeded")).toBeNull();
    expect(view.applied).not.toHaveBeenCalled();
  });
  beforeEach(async () => {
    vi.resetAllMocks();
    i18n.addResourceBundle(
      "en",
      "translation",
      { reliability: en.reliability },
      true,
      true,
    );
    await i18n.changeLanguage("en");
  });
  it("ignores a late preview after changing clients", async () => {
    const old = deferred<ConfigurationPlan>();
    api.preview
      .mockReturnValueOnce(old.promise)
      .mockResolvedValueOnce(plan(codex));
    const result = setup();
    result.change(codex);
    await screen.findByText("codex/config");
    await act(async () => old.resolve(plan(claude)));
    expect(screen.queryByText("claude/config")).toBeNull();
    expect(screen.getByRole("button", { name: "Apply changes" })).toBeEnabled();
  });
  it("submits once, displays conflicts, and requires re-preview", async () => {
    api.preview.mockResolvedValue(plan(claude));
    api.apply.mockResolvedValue({
      schemaVersion: 1,
      status: "conflict",
      steps: [
        {
          resource: "configuration",
          status: "conflict",
          detail: "Native file changed",
        },
      ],
      safetyBackup: null,
      recoveryAvailable: false,
    });
    const result = setup();
    const apply = await screen.findByRole("button", { name: "Apply changes" });
    fireEvent.click(apply);
    fireEvent.click(apply);
    await waitFor(() =>
      expect(screen.getByRole("status")).toHaveTextContent(
        "Native file changed",
      ),
    );
    expect(api.apply).toHaveBeenCalledTimes(1);
    expect(result.applied).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Apply changes" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Preview again" }));
    await screen.findByRole("button", { name: "Apply changes" });
    expect(api.preview).toHaveBeenCalledTimes(2);
  });
  it("does not publish an old apply result into a newer client dialog", async () => {
    const old = deferred<OperationReport>();
    api.preview.mockImplementation(async (action: ConfigurationAction) =>
      plan(action),
    );
    api.apply.mockReturnValue(old.promise);
    const result = setup();
    fireEvent.click(
      await screen.findByRole("button", { name: "Apply changes" }),
    );
    result.change(codex);
    await screen.findByText("codex/config");
    await act(async () =>
      old.resolve({
        schemaVersion: 1,
        status: "succeeded",
        steps: [],
        safetyBackup: null,
        recoveryAvailable: false,
      }),
    );
    expect(screen.queryByRole("status")).toBeNull();
    expect(result.applied).not.toHaveBeenCalled();
    expect(screen.getByText("codex/config")).toBeVisible();
  });
});
