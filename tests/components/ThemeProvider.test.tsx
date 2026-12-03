import { act, fireEvent, render, screen } from "@testing-library/react";
import { ThemeProvider, useTheme } from "@/components/theme-provider";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

function ThemeControl() {
  const { theme, setTheme } = useTheme();
  return <button onClick={() => setTheme("dark")}>{theme}</button>;
}

it("keeps the interface and theme controls usable when storage is blocked", () => {
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  );
  vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
    throw new DOMException("blocked", "SecurityError");
  });
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new DOMException("full", "QuotaExceededError");
  });
  try {
    render(
      <ThemeProvider defaultTheme="light">
        <ThemeControl />
      </ThemeProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "light" }));
    expect(screen.getByRole("button", { name: "dark" })).toBeInTheDocument();
    expect(document.documentElement).toHaveClass("dark");
  } finally {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    document.documentElement.classList.remove(
      "dark",
      "light",
      "theme-switching",
    );
  }
});

it("follows OS changes only in system mode and unsubscribes when explicitly set", () => {
  const media = Object.assign(new EventTarget(), { matches: false });
  const remove = vi.spyOn(media, "removeEventListener");
  const match = vi.fn(() => media);
  vi.stubGlobal("matchMedia", match);
  try {
    render(
      <ThemeProvider storageKey="test-system-theme">
        <ThemeControl />
      </ThemeProvider>,
    );
    expect(document.documentElement).toHaveClass("light");
    act(() => {
      media.matches = true;
      media.dispatchEvent(new Event("change"));
    });
    expect(document.documentElement).toHaveClass("dark");
    fireEvent.click(screen.getByRole("button", { name: "system" }));
    expect(remove).toHaveBeenCalledTimes(1);
    act(() => {
      media.matches = false;
      media.dispatchEvent(new Event("change"));
    });
    expect(document.documentElement).toHaveClass("dark");
    expect(match).toHaveBeenCalledTimes(1);
  } finally {
    window.localStorage.removeItem("test-system-theme");
    vi.unstubAllGlobals();
  }
});

it("falls back to light without matchMedia and still accepts an explicit choice", () => {
  vi.stubGlobal("matchMedia", undefined);
  try {
    render(
      <ThemeProvider storageKey="test-missing-media">
        <ThemeControl />
      </ThemeProvider>,
    );
    expect(document.documentElement).toHaveClass("light");
    fireEvent.click(screen.getByRole("button", { name: "system" }));
    expect(document.documentElement).toHaveClass("dark");
  } finally {
    window.localStorage.removeItem("test-missing-media");
    vi.unstubAllGlobals();
  }
});
