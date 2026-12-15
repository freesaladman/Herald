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
      parseMainHash("#/main?section=connections&connection=a%20b&wizard=1"),
    ).toEqual({ section: "connections", connection: "a b", wizard: true });
  });
});

describe("MainWindow", () => {
  it("opens the tab named in the hash", async () => {
    setup("#/main?section=hooks");
    expect(screen.getByRole("heading", { name: "hooks" })).toBeTruthy();
    expect(
      screen.getByRole("tab", { name: "hooks" }).getAttribute("aria-selected"),
    ).toBe("true");
  });

  it("switches tabs and hosts Connections", async () => {
    setup("#/main");
    await userEvent.click(screen.getByRole("tab", { name: "connections" }));
    expect(await screen.findByLabelText("Add connection")).toBeTruthy();
    expect(screen.queryByText("configuration")).toBeNull();
  });

  it("main-navigate opens the add wizard on an already-open connections tab", async () => {
    setup("#/main?section=connections");
    await screen.findByLabelText("Add connection");
    await new Promise((r) => setTimeout(r, 20));
    await emit(EVENT_MAIN_NAVIGATE, { section: "connections", wizard: true });
    expect(await screen.findByText("new", { selector: "strong" })).toBeTruthy();
    expect(screen.queryByLabelText("Add connection")).toBeNull();
  });

  it("main-navigate opens the edit view on an already-open connections tab", async () => {
    setup("#/main?section=connections");
    await screen.findByLabelText("Add connection");
    await new Promise((r) => setTimeout(r, 20));
    await emit(EVENT_MAIN_NAVIGATE, {
      section: "connections",
      connection: "conn-a",
    });
    await waitFor(() => expect(screen.queryByLabelText("Add connection")).toBeNull());
    expect(screen.getByText("conn-a", { selector: "strong" })).toBeTruthy();
    expect(screen.queryByText("new", { selector: "strong" })).toBeNull();
  });
});
