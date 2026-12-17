import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { EVENT_MAIN_NAVIGATE, type UiState } from "../api";
import { MainWindow, parseMainHash } from "./MainWindow";

const ui: UiState = {
  pinned: false,
  muted: false,
  snoozedUntilUtc: null,
  configErrors: [],
  secretsNative: true,
  connections: [
    {
      id: "conn-a",
      provider: "ado",
      authMethod: "pat",
      authState: "ok",
      identity: null,
      secretLabel: "Personal access token",
      disabledSources: [],
    },
  ],
};

function setup(hash: string) {
  location.hash = hash;
  mockIPC(
    (cmd) => {
      if (cmd === "get_ui_state") return ui;
      if (cmd === "get_connection_draft") return null;
      if (cmd === "query_subjects" || cmd === "distinct_values") return [];
      return null;
    },
    { shouldMockEvents: true },
  );
  render(<MainWindow />);
}

afterEach(() => {
  cleanup();
  clearMocks();
  location.hash = "";
});

describe("parseMainHash", () => {
  it("defaults and decodes", () => {
    expect(parseMainHash("#/main").section).toBe("events");
    expect(parseMainHash("#/main?section=bogus").section).toBe("events");
    expect(
      parseMainHash("#/main?section=settings&connection=a%20b&wizard=1"),
    ).toEqual({ section: "settings", connection: "a b", wizard: true });
  });
});

describe("MainWindow", () => {
  it("health strip shows each connection's auth state and opens its settings", async () => {
    ui.connections.push({ ...ui.connections[0], id: "contoso", authState: "invalid" });
    try {
      setup("#/main");
      const a = await screen.findByRole("button", { name: "conn-a: ok" });
      const c = screen.getByRole("button", { name: "contoso: invalid" });
      expect(a.getAttribute("data-auth")).toBe("ok");
      expect(c.getAttribute("data-auth")).toBe("invalid");
      await userEvent.click(c);
      expect(
        screen
          .getByRole("tab", { name: "settings" })
          .getAttribute("aria-selected"),
      ).toBe("true");
      expect(await screen.findByRole("heading", { name: "edit contoso connection" })).toBeTruthy();
    } finally {
      ui.connections.pop();
    }
  });

  it("opens the tab named in the hash", async () => {
    setup("#/main?section=hooks");
    expect(screen.getByRole("heading", { name: /hooks/ })).toBeTruthy();
    expect(
      screen.getByRole("tab", { name: "hooks" }).getAttribute("aria-selected"),
    ).toBe("true");
  });

  it("switches tabs and hosts Connections", async () => {
    setup("#/main");
    await userEvent.click(screen.getByRole("tab", { name: "settings" }));
    expect(await screen.findByLabelText("Add connection")).toBeTruthy();
    expect(screen.queryByText("configuration")).toBeNull();
  });

  it("main-navigate opens the add wizard on an already-open settings tab", async () => {
    setup("#/main?section=settings");
    await screen.findByLabelText("Add connection");
    await new Promise((r) => setTimeout(r, 20));
    await emit(EVENT_MAIN_NAVIGATE, { section: "settings", wizard: true });
    expect(await screen.findByRole("heading", { name: "new connection" })).toBeTruthy();
    expect(screen.queryByLabelText("Add connection")).toBeNull();
  });

  it("main-navigate opens the edit view on an already-open settings tab", async () => {
    setup("#/main?section=settings");
    await screen.findByLabelText("Add connection");
    await new Promise((r) => setTimeout(r, 20));
    await emit(EVENT_MAIN_NAVIGATE, {
      section: "settings",
      connection: "conn-a",
    });
    await waitFor(() => expect(screen.queryByLabelText("Add connection")).toBeNull());
    expect(screen.getByRole("heading", { name: "edit conn-a connection" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "new connection" })).toBeNull();
  });
});
