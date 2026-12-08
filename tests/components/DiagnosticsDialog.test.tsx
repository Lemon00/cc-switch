import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { DiagnosticsDialog } from "@/components/diagnostics/DiagnosticsDialog";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import zh from "@/i18n/locales/zh.json";
import messages from "../fixtures/reliability-messages.json";
const api = vi.hoisted(() => ({ diagnose: vi.fn(), exportReport: vi.fn() }));
vi.mock("@/lib/api/reliability", () => ({ reliabilityApi: api }));
const report = {
  schemaVersion: 1,
  app: "codex",
  revision: "one",
  generatedAt: "2026-12-07T00:00:00Z",
  readOnly: true,
  configPaths: [],
  checks: [
    {
      code: "config.invalid",
      stage: "configuration",
      status: "error",
      summary: messages.invalid,
      evidence: [messages.count],
      actions: ["restore_backup"],
    },
  ],
};
function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const navigate = vi.fn();
  const view = render(
    <QueryClientProvider client={client}>
      <DiagnosticsDialog
        app="codex"
        open
        onClose={vi.fn()}
        providers={[]}
        onNavigate={navigate}
      />
    </QueryClientProvider>,
  );
  return { ...view, navigate };
}
describe("diagnostics", () => {
  beforeEach(async () => {
    vi.resetAllMocks();
    i18n.addResourceBundle(
      "en",
      "translation",
      { reliability: en.reliability, common: { retry: "Retry" } },
      true,
      true,
    );
    await i18n.changeLanguage("en");
  });
  it("retries a failed local check and opens the recovery destination", async () => {
    api.diagnose
      .mockRejectedValueOnce(new Error("inspection failed"))
      .mockResolvedValue(report);
    const view = setup();
    await screen.findByText("inspection failed");
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await screen.findByText(/The configuration file could not be parsed/);
    fireEvent.click(
      screen.getAllByRole("button", { name: "Backup and restore" })[0],
    );
    expect(view.navigate).toHaveBeenCalledWith("backups");
  });
  it("renders core message keys and parameters in the selected language", async () => {
    api.diagnose.mockResolvedValue(report);
    i18n.addResourceBundle(
      "zh",
      "translation",
      { reliability: zh.reliability },
      true,
      true,
    );
    setup();
    await screen.findByText(/The configuration file could not be parsed/);
    expect(screen.getByText("Providers: 1")).toBeVisible();
    expect(screen.queryByText(messages.invalid.text)).toBeNull();
    await act(async () => {
      await i18n.changeLanguage("zh");
    });
    expect(screen.getByText(/配置文件无法解析/)).toBeVisible();
    expect(screen.getByText("供应商数量：1")).toBeVisible();
  });
  it("does not export a late report after leaving the client", async () => {
    api.diagnose.mockResolvedValue(report);
    let resolve!: (value: unknown) => void;
    api.exportReport.mockReturnValue(
      new Promise((done) => {
        resolve = done;
      }),
    );
    const clipboard = vi.fn();
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: clipboard },
    });
    const view = setup();
    fireEvent.click(
      screen.getByRole("button", { name: "Copy redacted report" }),
    );
    await waitFor(() => expect(api.exportReport).toHaveBeenCalledOnce());
    view.unmount();
    await act(async () => resolve(report));
    expect(clipboard).not.toHaveBeenCalled();
  });
});
