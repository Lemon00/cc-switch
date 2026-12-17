import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import i18n from "i18next";
import { authApi } from "@/lib/api";
import zh from "@/i18n/locales/zh.json";
import { ProviderCard } from "@/components/providers/ProviderCard";
import type { Provider } from "@/types";
import { createTestQueryClient } from "../utils/testQueryClient";
vi.mock("@/components/providers/ProviderCardActions", () => ({
  ProviderCardActions: () => null,
}));
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));
vi.mock("@/components/UsageFooter", () => ({ default: () => null }));
vi.mock("@/components/SubscriptionQuotaFooter", () => ({
  default: ({ appId }: { appId: string }) => (
    <span data-testid="subscription-quota">{appId}</span>
  ),
}));

vi.mock("@/components/CodexOauthQuotaFooter", () => ({ default: () => null }));

vi.mock("@/components/AgyAccountQuotaFooter", () => ({
  default: ({ accountId }: { accountId: string }) => (
    <span data-testid="agy-account-quota">{accountId}</span>
  ),
}));
const platform = vi.hoisted(() => ({ os: "windows" }));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isWindows: () => platform.os === "windows",
  isLinux: () => platform.os === "linux",
}));
vi.mock("@/lib/query/failover", () => ({
  useProviderHealth: () => ({ data: undefined }),
}));
vi.mock("@/lib/query/queries", () => ({
  useUsageQuery: () => ({ data: undefined }),
}));
function renderCard(provider: Provider, appId: "agy" = "agy") {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ProviderCard
        provider={provider}
        appId={appId}
        isCurrent={false}
        presentation={{ chips: [], buttons: [] }}
        onEdit={vi.fn()}
        onDelete={vi.fn()}
        onConfigureUsage={vi.fn()}
        onOpenWebsite={vi.fn()}
        onDuplicate={vi.fn()}
      />
    </QueryClientProvider>,
  );
}
const relay: Provider = {
  id: "relay",
  name: "Relay",
  settingsConfig: {
    env: {
      GEMINI_API_KEY: "k",
      GOOGLE_GEMINI_BASE_URL: "https://relay.example.com",
    },
    config: { model: { name: "Gemini 3.1 Pro (High)" } },
  },
};
describe("ProviderCard Antigravity model", () => {
  it("prefers the gateway default over the legacy display name", () => {
    renderCard({
      ...relay,
      settingsConfig: {
        ...relay.settingsConfig,
        gateway: { models: ["first", "second"], defaultModel: "second" },
      },
    });
    expect(screen.getByText("second")).toBeInTheDocument();
    expect(screen.queryByText("Gemini 3.1 Pro (High)")).not.toBeInTheDocument();
  });
  it("shows the configured model instead of the endpoint", () => {
    renderCard(relay);
    expect(screen.getByText("Gemini 3.1 Pro (High)")).toBeInTheDocument();
    expect(
      screen.queryByText("https://relay.example.com"),
    ).not.toBeInTheDocument();
  });
  it("falls back to GEMINI_MODEL and leaves other apps alone", () => {
    renderCard({
      ...relay,
      settingsConfig: { env: { GEMINI_MODEL: "Gemini 3.8 Flash (Low)" } },
    });
    expect(screen.getByText("Gemini 3.8 Flash (Low)")).toBeInTheDocument();
  });
});
describe("ProviderCard Antigravity official quota", () => {
  const official: Provider = {
    id: "official",
    name: "Antigravity",
    category: "official",
    settingsConfig: { config: {} },
    meta: {
      usage_script: {
        enabled: true,
        language: "javascript",
        code: "",
        templateType: "official_subscription",
      },
    },
  };
  it("shows the signed-in quota once official usage is turned on", () => {
    renderCard(official);
    expect(screen.getByTestId("subscription-quota")).toHaveTextContent("agy");
  });
  it("stays hidden while usage is off", () => {
    renderCard({
      ...official,
      meta: {
        usage_script: { ...official.meta!.usage_script!, enabled: false },
      },
    });
    expect(screen.queryByTestId("subscription-quota")).not.toBeInTheDocument();
  });
  const bound: Provider = {
    ...official,
    meta: {
      ...official.meta,
      authBinding: {
        source: "managed_account",
        authProvider: "agy_oauth",
        accountId: "sub-b",
      },
    },
  };
  it("distinguishes the bound quota account from the native sign-in", async () => {
    i18n.addResource(
      "zh",
      "translation",
      "authCenter.agy.bindingStatus",
      zh.authCenter.agy.bindingStatus,
    );
    const status = vi.spyOn(authApi, "authGetStatus").mockResolvedValue({
      provider: "agy_oauth",
      authenticated: true,
      default_account_id: "sub-a",
      accounts: ["a", "b"].map((name) => ({
        id: `sub-${name}`,
        provider: "agy_oauth" as const,
        login: `${name}@example.test`,
        avatar_url: null,
        authenticated_at: 1,
        is_default: name === "a",
        requires_reauth: false,
      })),
    });
    try {
      renderCard(bound);
      expect(
        await screen.findByText(
          "绑定与额度：b@example.test · 原生登录：a@example.test",
        ),
      ).toBeInTheDocument();
      expect(screen.getByTestId("agy-account-quota")).toHaveTextContent(
        "sub-b",
      );
    } finally {
      status.mockRestore();
    }
  });
  it.each(["windows", "linux"])(
    "shows the bound account's quota on %s, not agy's current sign-in",
    (os) => {
      platform.os = os;
      renderCard(bound);
      expect(screen.getByTestId("agy-account-quota")).toHaveTextContent(
        "sub-b",
      );
      expect(
        screen.queryByTestId("subscription-quota"),
      ).not.toBeInTheDocument();
    },
  );
  it("ignores the binding where accounts cannot be switched", () => {
    platform.os = "unsupported";
    renderCard(bound);
    expect(screen.getByTestId("subscription-quota")).toHaveTextContent("agy");
    expect(screen.queryByTestId("agy-account-quota")).not.toBeInTheDocument();
    platform.os = "windows";
  });
});
