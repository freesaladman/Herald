import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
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

beforeEach(() => {
  scrollIntoView.mockReset();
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
  it("renders a header per section above its box", () => {
    view();
    expect(screen.queryByRole("heading", { name: "general" })).toBeNull();
    expect(screen.getByRole("heading", { level: 1, name: "personalization" })).toBeTruthy();
    expect(screen.getByRole("heading", { level: 1, name: /connections\s*\[1\]/ })).toBeTruthy();
    expect(screen.queryAllByRole("heading", { level: 2 })).toHaveLength(0);
    expect(screen.getByRole("radiogroup", { name: "Theme" })).toBeTruthy();
    expect(screen.queryByText("theme")).toBeNull();
    expect(screen.getByLabelText("Add connection")).toBeTruthy();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(scrollIntoView).not.toHaveBeenCalled();
  });

  it("startWizard opens the wizard and scrolls to connections", () => {
    view({ startWizard: true });
    expect(screen.getByRole("heading", { name: "new connection" })).toBeTruthy();
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
  });

  it("initialEditId opens the edit view and scrolls to connections", () => {
    view({ initialEditId: "conn-a" });
    expect(screen.getByRole("heading", { name: "edit conn-a connection" })).toBeTruthy();
    expect(scrollIntoView).toHaveBeenCalledTimes(1);
  });
});
