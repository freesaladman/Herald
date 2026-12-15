import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { ConnectionStatus } from "../api";
import { SettingsView } from "./SettingsView";

const conns: ConnectionStatus[] = [
  {
    id: "conn-a",
    provider: "ado",
    authMethod: "pat",
    authState: "ok",
    identity: null,
    secretLabel: "Personal access token",
    disabledSources: [],
  },
];

const scrollIntoView = vi.fn();
let scrolled: string[] = [];

beforeEach(() => {
  scrolled = [];
  scrollIntoView.mockReset();
  scrollIntoView.mockImplementation(function (this: Element) {
    scrolled.push(this.id);
  });
  Element.prototype.scrollIntoView = scrollIntoView;
  mockIPC((cmd) => (cmd === "get_connection_draft" ? null : null));
});

afterEach(() => {
  cleanup();
  clearMocks();
});

function view(props: { startWizard?: boolean; initialEditId?: string } = {}) {
  render(<SettingsView connections={conns} secretsNative {...props} />);
}

describe("SettingsView", () => {
  it("renders general (theme) and connections sections without scrolling", () => {
    view();
    expect(screen.getByRole("group", { name: "Theme" })).toBeTruthy();
    expect(screen.getByLabelText("Add connection")).toBeTruthy();
    expect(document.getElementById("settings-general")).toBeTruthy();
    expect(document.getElementById("settings-connections")).toBeTruthy();
    expect(scrollIntoView).not.toHaveBeenCalled();
  });

  it("nav links scroll to their section", async () => {
    view();
    await userEvent.click(screen.getByRole("link", { name: "connections" }));
    await userEvent.click(screen.getByRole("link", { name: "general" }));
    expect(scrolled).toEqual(["settings-connections", "settings-general"]);
  });

  it("startWizard opens the wizard and scrolls to connections", () => {
    view({ startWizard: true });
    expect(screen.getByText("new", { selector: "strong" })).toBeTruthy();
    expect(scrolled).toEqual(["settings-connections"]);
  });

  it("initialEditId opens the edit view and scrolls to connections", () => {
    view({ initialEditId: "conn-a" });
    expect(screen.getByText("conn-a", { selector: "strong" })).toBeTruthy();
    expect(scrolled).toEqual(["settings-connections"]);
  });
});
