import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { BackupListSection } from "@/components/settings/BackupListSection";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import messages from "../fixtures/reliability-messages.json";
const mocks = vi.hoisted(() => ({
  previewRestore: vi.fn(),
  restore: vi.fn(),
  loadError: null as Error | null,
  refetch: vi.fn(),
}));
vi.mock("@/lib/api/reliability", () => ({ reliabilityApi: mocks }));
vi.mock("@/hooks/useBackupManager", () => ({
  useBackupManager: () => ({
    backups: [
      {
        filename: "selected.db",
        sizeBytes: 20,
        createdAt: "2026-12-07T00:00:00Z",
      },
    ],
    isLoading: false,
    isError: !!mocks.loadError,
    error: mocks.loadError,
    refetch: mocks.refetch,
    create: vi.fn(),
    rename: vi.fn(),
    remove: vi.fn(),
  }),
}));
vi.mock("@/components/settings/BackupStorageSection", () => ({
  BackupStorageSection: () => null,
  formatBytes: String,
}));

const plan = {
  schemaVersion: 1,
  revision: "state",
  backup: {
    filename: "selected.db",
    fingerprint: "file",
    providers: 2,
    mcpServers: 1,
    prompts: 3,
  },
  effects: [messages.restore],
};
function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  client.setQueryData(["providers", "claude"], "old-provider");
  render(
    <QueryClientProvider client={client}>
      <BackupListSection onSettingsChange={vi.fn()} />
    </QueryClientProvider>,
  );
  return client;
}

describe("BackupListSection restore flow", () => {
  beforeEach(async () => {
    i18n.addResourceBundle(
      "en",
      "translation",
      { reliability: en.reliability, common: { retry: "Retry" } },
      true,
      true,
    );
    await i18n.changeLanguage("en");
    vi.resetAllMocks();
    mocks.loadError = null;
    mocks.previewRestore.mockResolvedValue(plan);
  });
  it("keeps list failures visible and offers retry", () => {
    mocks.loadError = new Error("Cannot read backup directory");
    setup();
    const alert = screen.getByRole("alert");
    expect(alert).toHaveTextContent(mocks.loadError.message);
    fireEvent.click(within(alert).getByRole("button"));
    expect(mocks.refetch).toHaveBeenCalledOnce();
  });
  it.each(["succeeded", "partial", "conflict"])(
    "previews first and retains the %s report while discarding stale query data",
    async (status) => {
      mocks.restore.mockResolvedValue({
        schemaVersion: 1,
        status,
        safetyBackup: "safety.db",
        recoveryAvailable: false,
        steps: [
          {
            resource: "prompts",
            status: status === "partial" ? "failed" : "completed",
            detail: status === "partial" ? "Projection failed" : null,
          },
        ],
      });
      const client = setup();
      fireEvent.click(screen.getByRole("button", { name: "Restore" }));
      await screen.findByText(en.reliability.messages.effect.safety_backup);
      expect(screen.queryByText(messages.restore.text)).not.toBeInTheDocument();
      expect(mocks.restore).not.toHaveBeenCalled();
      const apply = screen.getByRole("button", { name: "Restore backup" });
      fireEvent.click(apply);
      fireEvent.click(apply);
      await waitFor(() => expect(mocks.restore).toHaveBeenCalledWith(plan));
      expect(mocks.restore).toHaveBeenCalledTimes(1);
      await waitFor(() =>
        expect(screen.getByRole("status")).toHaveTextContent("safety.db"),
      );
      await waitFor(() =>
        expect(client.getQueryData(["providers", "claude"])).toBeUndefined(),
      );
      if (status === "partial")
        expect(screen.getByRole("status")).toHaveTextContent(
          "Projection failed",
        );
      if (status !== "succeeded")
        expect(
          screen.getByRole("button", { name: "Preview again" }),
        ).toBeEnabled();
      expect(
        screen.queryByRole("button", { name: "Restore backup" }),
      ).toBeNull();
    },
  );
  it("requires a fresh preview after a transport failure", async () => {
    mocks.restore.mockRejectedValue(new Error("Connection lost"));
    setup();
    fireEvent.click(screen.getByRole("button", { name: "Restore" }));
    await screen.findByText(en.reliability.messages.effect.safety_backup);
    fireEvent.click(screen.getByRole("button", { name: "Restore backup" }));
    await screen.findByText("Connection lost");
    expect(
      screen.getByRole("button", { name: "Restore backup" }),
    ).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Preview again" }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Restore backup" }),
      ).toBeEnabled(),
    );
    expect(mocks.previewRestore).toHaveBeenCalledTimes(2);
  });
});
