import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import { ModelProfilesDialog } from "@/components/providers/ModelProfilesDialog";
const api = vi.hoisted(() => ({
  get: vi.fn(),
  apply: vi.fn(),
  verify: vi.fn(),
}));
vi.mock("@/lib/api/modelProfiles", () => ({ modelProfilesApi: api }));
vi.mock("@/lib/modelsDev", () => ({
  fetchModelsDev: vi.fn().mockResolvedValue({}),
}));
function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <ModelProfilesDialog app="codex" providerId="a" onClose={vi.fn()} />
    </QueryClientProvider>,
  );
}
describe("model profiles", () => {
  beforeEach(async () => {
    vi.resetAllMocks();
    i18n.addResourceBundle(
      "en",
      "translation",
      { modelProfiles: en.modelProfiles },
      true,
      true,
    );
    await i18n.changeLanguage("en");
    api.get.mockResolvedValue({
      schemaVersion: 1,
      revision: "reviewed-snapshot",
      app: "codex",
      providerId: "a",
      catalogUpdatedAt: 1234,
      textVerificationAvailable: true,
      models: [
        {
          model: "m",
          displayName: "Model M",
          protocol: "openai_responses",
          evidence: [
            {
              field: "context",
              value: 42,
              source: "saved_configuration",
              observedAt: null,
              stale: false,
            },
            {
              field: "context",
              value: 128000,
              source: "models.dev/vendor",
              observedAt: 1234,
              stale: true,
            },
          ],
          limitations: ["catalog_is_not_validation"],
          verification: null,
        },
      ],
    });
  });
  it("shows conflicting evidence and requires explicit action for billable verification", async () => {
    api.verify.mockResolvedValue({
      testedAt: 1,
      success: true,
      scope: "upstream_text:/v1/responses",
      protocol: "openai_responses",
      current: false,
      detail: "Text observed",
    });
    setup();
    await screen.findByText("Model M");
    expect(screen.getByText("42")).toBeVisible();
    expect(screen.getByText("128000")).toBeVisible();
    expect(api.verify).not.toHaveBeenCalled();
    expect(screen.getByText(en.modelProfiles.billable)).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", { name: en.modelProfiles.verify }),
    );
    await waitFor(() =>
      expect(api.verify).toHaveBeenCalledWith("codex", "a", "m"),
    );
    expect(await screen.findByRole("status")).toHaveTextContent(
      en.modelProfiles.stale,
    );
  });
  it("applies the displayed revision and shows conflicts without a success claim", async () => {
    api.apply.mockRejectedValue(new Error("Provider or catalog changed"));
    setup();
    await screen.findByText("Model M");
    fireEvent.click(
      screen.getByRole("button", { name: en.modelProfiles.apply }),
    );
    await waitFor(() =>
      expect(api.apply).toHaveBeenCalledWith("codex", "a", "reviewed-snapshot"),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Provider or catalog changed",
    );
    fireEvent.click(screen.getByRole("button", { name: /retry|重试/i }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    expect(screen.getByText("42")).toBeVisible();
  });
  it("hides the probe when the core reports an unsupported account", async () => {
    const report = await api.get();
    api.get.mockResolvedValue({ ...report, textVerificationAvailable: false });
    setup();
    await screen.findByText("Model M");
    expect(
      screen.queryByRole("button", { name: en.modelProfiles.verify }),
    ).toBeNull();
    expect(api.verify).not.toHaveBeenCalled();
  });
});
