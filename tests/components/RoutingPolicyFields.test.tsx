import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import en from "@/i18n/locales/en.json";
import { RoutingPolicyFields } from "@/components/providers/mode/RoutingPolicyFields";
import type { RoutingPolicy } from "@/lib/api/routing";
const api = vi.hoisted(() => ({ get: vi.fn(), save: vi.fn() }));
vi.mock("@/lib/api/routing", () => ({ routingApi: api }));
vi.mock("@/lib/query/queries", () => ({
  useProvidersQuery: () => ({
    data: {
      providers: {
        a: { id: "a", name: "A", settingsConfig: {} },
        b: { id: "b", name: "B", settingsConfig: {} },
      },
    },
  }),
}));
const defaults: RoutingPolicy = {
  revision: "snapshot",
  schemaVersion: 1,
  strategy: "round_robin",
  sessionAffinity: false,
  priority: [],
};
function setup(app: "claude" | "codex" = "claude") {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const view = (app: "claude" | "codex") => (
    <QueryClientProvider client={client}>
      <RoutingPolicyFields key={app} app={app} />
    </QueryClientProvider>
  );
  const result = render(view(app));
  return {
    ...result,
    change: (next: "claude" | "codex") => result.rerender(view(next)),
  };
}
describe("aggregation policy controls", () => {
  beforeEach(async () => {
    vi.resetAllMocks();
    i18n.addResourceBundle(
      "en",
      "translation",
      { routing: en.routing },
      true,
      true,
    );
    await i18n.changeLanguage("en");
    api.get.mockResolvedValue(defaults);
  });
  it("persists affinity and reloads the saved policy", async () => {
    api.save.mockImplementation(async (_app, policy) => {
      api.get.mockResolvedValue(policy);
    });
    setup();
    fireEvent.click(await screen.findByRole("switch"));
    await waitFor(() =>
      expect(api.save).toHaveBeenCalledWith("claude", {
        ...defaults,
        sessionAffinity: true,
      }),
    );
    await waitFor(() =>
      expect(screen.getByRole("switch")).toHaveAttribute(
        "data-state",
        "checked",
      ),
    );
  });
  it("reorders priorities and removes deleted accounts from the submitted order", async () => {
    api.get.mockResolvedValue({
      ...defaults,
      strategy: "priority",
      priority: ["deleted", "a", "b"],
    });
    api.save.mockResolvedValue(undefined);
    setup();
    fireEvent.click(await screen.findByRole("button", { name: "Move up b" }));
    await waitFor(() =>
      expect(api.save).toHaveBeenCalledWith("claude", {
        ...defaults,
        strategy: "priority",
        priority: ["b", "a"],
      }),
    );
  });
  it("does not replace a new app with a late response", async () => {
    let resolve!: (value: RoutingPolicy) => void;
    api.get
      .mockReturnValueOnce(
        new Promise<RoutingPolicy>((done) => {
          resolve = done;
        }),
      )
      .mockResolvedValueOnce({ ...defaults, sessionAffinity: true });
    const ui = setup();
    ui.change("codex");
    await screen.findByRole("switch", { checked: true });
    await act(async () => resolve(defaults));
    expect(screen.getByRole("switch")).toHaveAttribute("data-state", "checked");
  });
  it("allows affinity changes after a priority account was deleted", async () => {
    api.get.mockResolvedValue({ ...defaults, priority: ["deleted", "a"] });
    api.save.mockResolvedValue(undefined);
    setup();
    fireEvent.click(await screen.findByRole("switch"));
    await waitFor(() =>
      expect(api.save).toHaveBeenCalledWith("claude", {
        ...defaults,
        priority: ["a"],
        sessionAffinity: true,
      }),
    );
  });
  it("shows save errors without changing the displayed persisted value", async () => {
    api.save.mockRejectedValue(new Error("write rejected"));
    setup();
    fireEvent.click(await screen.findByRole("switch"));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "write rejected",
    );
    expect(screen.getByRole("switch")).toHaveAttribute(
      "data-state",
      "unchecked",
    );
  });
});
