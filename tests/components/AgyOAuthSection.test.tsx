import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render as rtlRender, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { AgyOAuthSection } from "@/components/providers/forms/AgyOAuthSection";
const mocks = vi.hoisted(() => ({
  useManagedAuth: vi.fn(),
  openExternal: vi.fn(),
  importCurrent: vi.fn(),
  submitPaste: vi.fn(),
  openDesktop: vi.fn(),
  openTerminal: vi.fn(),
}));
vi.mock("@/components/providers/forms/hooks/useManagedAuth", () => ({
  useManagedAuth: mocks.useManagedAuth,
}));
// 「N 个供应商在用」要读供应商列表（React Query）；这里不关心，给空
vi.mock("@/components/providers/forms/hooks/useManagedAccountUsers", () => ({
  useManagedAccountUsers: () => () => [],
}));
// 额度列单独查询（React Query）；这里只看每个号有没有挂上
vi.mock("@/components/settings/auth/AccountQuota", () => ({
  AgyAccountQuota: ({ accountId }: { accountId: string }) => (
    <span data-testid="agy-quota">{accountId}</span>
  ),
}));
vi.mock("@/lib/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...actual,
    settingsApi: { ...actual.settingsApi, openExternal: mocks.openExternal },
    authApi: {
      ...actual.authApi,
      agyAccountImportCurrent: mocks.importCurrent,
      agyAccountSubmitPaste: mocks.submitPaste,
      agyAccountOpenDesktop: mocks.openDesktop,
      agyAccountOpenLoginTerminal: mocks.openTerminal,
    },
  };
});
const baseAuth = () => ({
  accounts: [] as unknown[],
  defaultAccountId: null as string | null,
  isStatusSuccess: true,
  isStatusError: false,
  pollingState: "idle" as const,
  deviceCode: null as unknown,
  error: null,
  isPolling: false,
  isAddingAccount: false,
  isRemovingAccount: false,
  isSettingDefaultAccount: false,
  addAccount: vi.fn(),
  removeAccount: vi.fn(),
  setDefaultAccount: vi.fn(),
  cancelAuth: vi.fn(),
  logout: vi.fn(),
  refetchStatus: vi.fn(),
});
const account = (id: string, login: string) => ({
  id,
  provider: "agy_oauth",
  login,
  avatar_url: null,
  authenticated_at: 0,
  is_default: false,
  requires_reauth: false,
});
describe("AgyOAuthSection", () => {
  beforeEach(() => {
    mocks.useManagedAuth.mockReset();
    mocks.openExternal.mockReset();
    mocks.importCurrent
      .mockReset()
      .mockResolvedValue(account("a", "a@example.com"));
    mocks.submitPaste.mockReset().mockResolvedValue(undefined);
    mocks.openDesktop.mockReset().mockResolvedValue(undefined);
    mocks.openTerminal.mockReset().mockResolvedValue(undefined);
  });
  it("marks the account agy is signed in with and switches from the menu", async () => {
    const auth = baseAuth();
    auth.accounts = [
      account("a", "a@example.com"),
      account("b", "b@example.com"),
    ];
    auth.defaultAccountId = "a";
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);
    expect(mocks.useManagedAuth).toHaveBeenCalledWith("agy_oauth");
    const current = screen.getByText("a@example.com").parentElement!;
    expect(within(current).getByText("Antigravity 在用")).toBeInTheDocument();
    // 当前那个号的菜单里没有「切换」，另一个号有
    const chooseTarget = async () => {
      await userEvent.click(
        screen.getByRole("button", { name: "b@example.com 的更多操作" }),
      );
      await userEvent.click(
        await screen.findByRole("menuitem", {
          name: "切换 Antigravity 到这个账号",
        }),
      );
      const dialog = await screen.findByRole("dialog");
      expect(dialog).toHaveTextContent("b@example.com");
      expect(auth.setDefaultAccount).not.toHaveBeenCalled();
      return within(dialog);
    };
    const first = await chooseTarget();
    await userEvent.click(first.getByRole("button", { name: "common.cancel" }));
    const second = await chooseTarget();
    await userEvent.click(second.getByRole("button", { name: "确认切换" }));
    expect(auth.setDefaultAccount).toHaveBeenCalledTimes(1);
    expect(auth.setDefaultAccount).toHaveBeenCalledWith("b");
  });
  it("offers a same-account retry only when the previous switch is incomplete", async () => {
    const auth = {
      ...baseAuth(),
      defaultAccountId: "b",
      accounts: [account("b", "b@example.com")],
      authStatus: { switch_incomplete: true },
    };
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);
    const resume = screen.getByRole("button", {
      name: "authCenter.agy.finishSwitch",
    });
    expect(auth.setDefaultAccount).not.toHaveBeenCalled();
    await userEvent.click(resume);
    expect(auth.setDefaultAccount).toHaveBeenCalledWith("b");
  });
  it("shows the browser sign-in hint instead of a device code", async () => {
    const auth = baseAuth();
    Object.assign(auth, {
      isPolling: true,
      isAddingAccount: true,
      pollingState: "polling",
      deviceCode: {
        provider: "agy_oauth",
        device_code: "flow",
        user_code: "",
        verification_uri: "https://accounts.google.com/o/oauth2/v2/auth?x=1",
        expires_in: 600,
        interval: 1,
      },
    });
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);
    expect(
      screen.getByText(/已在浏览器打开 Google 登录页/),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("在浏览器中输入验证码："),
    ).not.toBeInTheDocument();
    await userEvent.click(
      screen.getByRole("button", { name: "重新打开登录页" }),
    );
    expect(mocks.openExternal).toHaveBeenCalledWith(
      "https://accounts.google.com/o/oauth2/v2/auth?x=1",
    );
  });
  it("imports an uncollected native login only after the user requests it", async () => {
    const auth = {
      ...baseAuth(),
      authStatus: { uncollected_login: "a@example.com" },
    };
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);
    expect(mocks.importCurrent).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "收录当前账号" }));
    expect(mocks.importCurrent).toHaveBeenCalledTimes(1);
    expect(auth.refetchStatus).toHaveBeenCalled();
  });
  it.each(["desktop", "terminal"])(
    "reopens the native %s login without an empty browser URL",
    async (surface) => {
      const auth = {
        ...baseAuth(),
        isPolling: true,
        isAddingAccount: true,
        pollingState: "polling",
        deviceCode: {
          device_code: "flow",
          verification_uri: "",
          login_surface: surface,
        },
      };
      mocks.useManagedAuth.mockReturnValue(auth);
      render(<AgyOAuthSection />);
      await userEvent.click(
        screen.getByRole("button", {
          name: surface === "desktop" ? "打开 Antigravity" : "重新打开终端",
        }),
      );
      expect(
        surface === "desktop" ? mocks.openDesktop : mocks.openTerminal,
      ).toHaveBeenCalledTimes(1);
      expect(mocks.openExternal).not.toHaveBeenCalled();
    },
  );
  it("submits a pasted authorization code to its ACP flow", async () => {
    mocks.useManagedAuth.mockReturnValue({
      ...baseAuth(),
      isPolling: true,
      isAddingAccount: true,
      pollingState: "polling",
      deviceCode: {
        device_code: "acp:flow",
        verification_uri: "https://accounts.google.com/authorize",
        login_surface: "acp",
      },
    });
    render(<AgyOAuthSection />);
    const submit = screen.getByRole("button", { name: "提交" });
    expect(submit).toBeDisabled();
    await userEvent.type(
      screen.getByRole("textbox", { name: "授权代码或回调地址" }),
      " code-123 ",
    );
    await userEvent.click(submit);
    expect(mocks.submitPaste).toHaveBeenCalledWith("acp:flow", "code-123");
    expect(
      await screen.findByText("已提交，正在完成登录…"),
    ).toBeInTheDocument();
  });
  it("shows quota for every account that can still sign in", () => {
    const auth = baseAuth();
    auth.accounts = [
      account("a", "a@example.com"),
      { ...account("b", "b@example.com"), requires_reauth: true },
      account("c", "c@example.com"),
    ];
    auth.defaultAccountId = "a";
    mocks.useManagedAuth.mockReturnValue(auth);
    render(<AgyOAuthSection />);
    const quotas = screen
      .getAllByTestId("agy-quota")
      .map((el) => el.textContent);
    // 不只是 Antigravity 在用的号，其他号也查；登录失效的不查
    expect(quotas).toEqual(["a", "c"]);
  });
});

function render(ui: React.ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return rtlRender(
    <QueryClientProvider client={client}>{ui}</QueryClientProvider>,
  );
}
