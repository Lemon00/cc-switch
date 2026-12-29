import { act, fireEvent, screen } from "@testing-library/react";
import { useForm } from "react-hook-form";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  AgyGatewayFields,
  agyGatewayFromSettings,
  agyGatewayToSettings,
  agyModelRowIssue,
  type AgyWireProtocol,
} from "@/components/providers/forms/AgyGatewayFields";
import { Form } from "@/components/ui/form";
import {
  fetchModelsForConfig,
  showFetchModelsError,
  type FetchedModel,
} from "@/lib/api/model-fetch";
import { toast } from "@/lib/toast";
import { renderWithQueryClient as render } from "../utils/testQueryClient";

vi.mock("@/lib/api/model-fetch", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/model-fetch")>()),
  fetchModelsForConfig: vi.fn(),
  showFetchModelsError: vi.fn(),
}));

function Gateway({
  baseUrl = "https://a.example.com",
  apiKey = "first",
  wireProtocol = "genai",
  customHeaders,
  models,
}: {
  baseUrl?: string;
  apiKey?: string;
  wireProtocol?: AgyWireProtocol;
  customHeaders?: Record<string, string>;
  models?: string[];
}) {
  const form = useForm();
  return (
    <Form {...form}>
      <AgyGatewayFields
        value={agyGatewayFromSettings({
          gateway: { wireProtocol, customHeaders, models },
        })}
        onChange={vi.fn()}
        apiKey={apiKey}
        baseUrl={baseUrl}
      />
    </Form>
  );
}

const fetchButton = () =>
  screen.getByRole("button", { name: "providerForm.fetchModels" });

function queueRequest() {
  let resolve!: (models: FetchedModel[]) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<FetchedModel[]>((ok, fail) => {
    resolve = ok;
    reject = fail;
  });
  vi.mocked(fetchModelsForConfig).mockReturnValueOnce(promise);
  return { resolve, reject };
}

describe("AgyGatewayFields", () => {
  beforeEach(() => {
    vi.mocked(fetchModelsForConfig).mockReset().mockResolvedValue([]);
  });
  it.each(["genai", "openai"] as const)(
    "sends valid gateway headers for %s without overriding managed credentials",
    async (wireProtocol) => {
      const pending = queueRequest();
      render(
        <Gateway
          wireProtocol={wireProtocol}
          customHeaders={{
            " User-Agent ": " test-client/1 ",
            "X-Team": " team ",
            "draft-header:1": "draft",
            "X-Blank": "  ",
            Host: "other.test",
            "X-CC-Switch-Token": "local",
            "Copilot-Session-Token": "private",
            " aUtHoRiZaTiOn ": "Bearer stale",
            "X-Api-Key": "stale",
            "X-Goog-Api-Key": "custom-google-key",
          }}
        />,
      );
      fireEvent.click(fetchButton());
      await act(async () => pending.resolve([]));
      expect(fetchModelsForConfig).toHaveBeenLastCalledWith(
        "https://a.example.com",
        "first",
        false,
        undefined,
        undefined,
        {
          apiFormat: wireProtocol === "genai" ? "agy-genai" : "agy-openai",
          requestHeaders: {
            "User-Agent": "test-client/1",
            "X-Team": "team",
            ...(wireProtocol === "genai"
              ? { "X-Goog-Api-Key": "custom-google-key" }
              : {}),
          },
        },
      );
    },
  );

  it("requires an endpoint for OpenAI and keeps Google's default only for GenAI", async () => {
    const { rerender } = render(<Gateway baseUrl=" " wireProtocol="openai" />);
    fireEvent.click(fetchButton());
    expect(fetchModelsForConfig).not.toHaveBeenCalled();
    expect(showFetchModelsError).toHaveBeenCalledWith(
      null,
      expect.any(Function),
      { hasApiKey: true, hasBaseUrl: false },
    );
    rerender(<Gateway baseUrl=" " />);
    const pending = queueRequest();
    fireEvent.click(fetchButton());
    await act(async () => pending.resolve([]));
    expect(fetchModelsForConfig).toHaveBeenCalledWith(
      "https://generativelanguage.googleapis.com",
      "first",
      false,
      undefined,
      undefined,
      expect.objectContaining({ apiFormat: "agy-genai" }),
    );
  });

  it("ignores superseded headers, including late errors, but keeps equivalent drafts", async () => {
    const old = queueRequest();
    const current = queueRequest();
    const { rerender } = render(<Gateway customHeaders={{ "X-Team": "a" }} />);
    fireEvent.click(fetchButton());
    rerender(
      <Gateway customHeaders={{ "x-team": " a ", "draft-header:1": "" }} />,
    );
    expect(fetchButton()).toBeDisabled();
    rerender(<Gateway customHeaders={{ "X-Team": "b" }} />);
    expect(fetchButton()).toBeEnabled();
    fireEvent.click(fetchButton());
    await act(async () => old.reject(new Error("old")));
    expect(showFetchModelsError).not.toHaveBeenCalled();
    expect(fetchButton()).toBeDisabled();
    rerender(
      <Gateway customHeaders={{ "X-Team": "c" }} models={["gemini-kept"]} />,
    );
    await act(async () => current.resolve([{ id: "late", ownedBy: null }]));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByDisplayValue("gemini-kept")).toBeInTheDocument();
  });

  it("preserves the effective protocol, default and metadata when reopening a padded row", () => {
    const draft = agyGatewayFromSettings({
      gateway: {
        wireProtocol: " openai ",
        models: ["gemini-a", " gemini-b "],
        defaultModel: "gemini-b",
        modelOptions: { "gemini-b": { displayName: "B" } },
      },
    });
    expect(agyGatewayToSettings(draft)).toEqual({
      wireProtocol: "openai",
      models: ["gemini-b", "gemini-a"],
      defaultModel: "gemini-b",
      modelOptions: { "gemini-b": { displayName: "B" } },
    });
  });

  it("keeps only the new endpoint's models when the old response arrives last", async () => {
    const old = queueRequest();
    const current = queueRequest();
    const { rerender } = render(<Gateway />);
    fireEvent.click(fetchButton());
    rerender(<Gateway baseUrl="https://b.example.com" />);
    expect(fetchButton()).toBeEnabled();
    fireEvent.click(fetchButton());
    const model = { id: "current", ownedBy: null };
    await act(async () => current.resolve([model, model]));
    await act(async () => old.resolve([{ id: "old", ownedBy: null }]));
    expect(screen.getByRole("checkbox", { name: "current" })).not.toBeChecked();
    expect(screen.queryByText("old")).not.toBeInTheDocument();
  });

  it.each([
    { apiKey: "second" },
    { wireProtocol: "openai" as const },
    { customHeaders: { "X-Team": "other" } },
  ])(
    "discards the picker and its selection when switching %o",
    async (next) => {
      vi.mocked(fetchModelsForConfig).mockResolvedValueOnce([
        { id: "shared", ownedBy: null },
      ]);
      const { rerender } = render(<Gateway />);
      fireEvent.click(fetchButton());
      fireEvent.click(await screen.findByRole("checkbox", { name: "shared" }));
      rerender(<Gateway {...next} />);
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
      vi.mocked(fetchModelsForConfig).mockResolvedValueOnce([
        { id: "shared", ownedBy: null },
      ]);
      fireEvent.click(fetchButton());
      expect(
        await screen.findByRole("checkbox", { name: "shared" }),
      ).not.toBeChecked();
    },
  );

  it("ignores old failures during a new request and late success after unmount", async () => {
    const old = queueRequest();
    const current = queueRequest();
    const { rerender, unmount } = render(<Gateway />);
    fireEvent.click(fetchButton());
    rerender(<Gateway apiKey="second" />);
    fireEvent.click(fetchButton());
    await act(async () => old.reject(new Error("stale")));
    expect(showFetchModelsError).not.toHaveBeenCalled();
    expect(fetchButton()).toBeDisabled();
    unmount();
    const success = vi.spyOn(toast, "success");
    try {
      await act(async () =>
        current.resolve([{ id: "too-late", ownedBy: null }]),
      );
      expect(success).not.toHaveBeenCalled();
    } finally {
      success.mockRestore();
    }
  });

  it.each(["9007199254740993", "9".repeat(310)])(
    "rejects lossy token limits: %s",
    (maxTokens) => {
      expect(agyModelRowIssue({ id: "custom", rowId: "row", maxTokens })).toBe(
        "limitInvalid",
      );
    },
  );
});
