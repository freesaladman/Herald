import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThemeSetting } from "./pane/ThemeSetting";
import {
  THEME_KEY,
  initTheme,
  parsePreference,
  readPreference,
  resolveTheme,
  setPreference,
} from "./theme";

type Listener = () => void;

function mockSystem(dark: boolean) {
  const listeners = new Set<Listener>();
  const mq = {
    matches: dark,
    addEventListener: (_: string, l: Listener) => listeners.add(l),
    removeEventListener: (_: string, l: Listener) => listeners.delete(l),
  };
  vi.stubGlobal("matchMedia", () => mq);
  return (next: boolean) => {
    mq.matches = next;
    listeners.forEach((l) => l());
  };
}

const root = () => document.documentElement.dataset.theme;

beforeEach(() => {
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

afterEach(() => vi.unstubAllGlobals());

describe("theme preference", () => {
  it("defaults to system and rejects junk", () => {
    expect(readPreference()).toBe("system");
    expect(parsePreference("purple")).toBe("system");
    expect(parsePreference("light")).toBe("light");
  });

  it("resolves system from prefers-color-scheme", () => {
    mockSystem(false);
    expect(resolveTheme("system")).toBe("light");
    expect(resolveTheme("dark")).toBe("dark");
    mockSystem(true);
    expect(resolveTheme("system")).toBe("dark");
    expect(resolveTheme("light")).toBe("light");
  });

  it("persists and applies a choice", () => {
    mockSystem(true);
    setPreference("light");
    expect(localStorage.getItem(THEME_KEY)).toBe("light");
    expect(root()).toBe("light");
  });

  it("follows the OS live only while set to system", () => {
    const flip = mockSystem(true);
    const stop = initTheme();
    expect(root()).toBe("dark");
    flip(false);
    expect(root()).toBe("light");
    setPreference("dark");
    flip(false);
    expect(root()).toBe("dark");
    stop();
  });

  it("applies a change made in another window", () => {
    mockSystem(true);
    const stop = initTheme();
    localStorage.setItem(THEME_KEY, "light");
    act(() => {
      window.dispatchEvent(new StorageEvent("storage", { key: THEME_KEY }));
    });
    expect(root()).toBe("light");
    stop();
  });
});

describe("ThemeSetting", () => {
  it("lists the three options and saves the pick", async () => {
    mockSystem(true);
    render(<ThemeSetting />);
    const group = screen.getByRole("radiogroup", { name: "Theme" });
    const pressed = () =>
      within(group)
        .getAllByRole("radio", { checked: true })
        .map((b) => b.textContent);
    expect(pressed()).toEqual(["system"]);
    await userEvent.click(within(group).getByRole("radio", { name: "light" }));
    expect(pressed()).toEqual(["light"]);
    expect(localStorage.getItem(THEME_KEY)).toBe("light");
    expect(root()).toBe("light");
  });
});
