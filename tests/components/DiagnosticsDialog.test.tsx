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
      summary: "Invalid native config",
      evidence: [],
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
    await screen.findByText(/Invalid native config/);
    fireEvent.click(
      screen.getAllByRole("button", { name: "Backup and restore" })[0],
    );
    expect(view.navigate).toHaveBeenCalledWith("backups");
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
