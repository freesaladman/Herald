import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { ConnectionStatus } from "../api";
import { Connections } from "./Connections";

function conn(over: Partial<ConnectionStatus> = {}): ConnectionStatus {
  return {
    id: "conn-a",
    provider: "ado",
    authMethod: "pat",
    authState: "missing",
    identity: null,
    secretLabel: "Personal access token",
    disabledSources: [],
    ...over,
  };
}

function setup(
  handler: (cmd: string, args: unknown) => unknown,
  c = conn(),
  secretsNative = true,
) {
  const calls: { cmd: string; args: unknown }[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    return handler(cmd, args);
  });
  render(<Connections connections={[c]} secretsNative={secretsNative} />);
  return calls;
}

afterEach(() => {
  cleanup();
  clearMocks();
  vi.useRealTimers();
  localStorage.clear();
  sessionStorage.clear();
});

describe("Connections", () => {
  it("saves the secret, clears the input and never touches web storage", async () => {
    const calls = setup(() => null);
    const input = screen.getByLabelText("Personal access token");
    await userEvent.type(input, "s3cret");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "set_secret")?.args).toEqual({
      connectionId: "conn-a",
      secret: "s3cret",
    });
    expect((input as HTMLInputElement).value).toBe("");
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("keeps the typed secret and shows the error when saving fails", async () => {
    setup((cmd) => {
      if (cmd === "set_secret") throw "keychain locked";
      return null;
    });
    const input = screen.getByLabelText("Personal access token");
    await userEvent.type(input, "s3cret");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("keychain locked")).toBeTruthy();
    expect((input as HTMLInputElement).value).toBe("s3cret");
    expect(localStorage.length).toBe(0);
    expect(sessionStorage.length).toBe(0);
  });

  it("keeps text typed while the save is in flight", async () => {
    let release: () => void = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    setup(async (cmd) => {
      if (cmd === "set_secret") await gate;
      return null;
    });
    const input = screen.getByLabelText("Personal access token");
    await userEvent.type(input, "old");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));
    await userEvent.type(input, "new");
    release();

    expect(await screen.findByText("Saved")).toBeTruthy();
    expect((input as HTMLInputElement).value).toBe("oldnew");
  });

  it("shows the identity on a successful test", async () => {
    setup((cmd) =>
      cmd === "test_connection"
        ? { id: "1", displayName: "Ann", uniqueName: "ann@x.com", groupIds: [] }
        : null,
    );
    await userEvent.click(
      screen.getByRole("button", { name: "Test connection" }),
    );
    expect(
      await screen.findByText("Signed in as Ann (ann@x.com)"),
    ).toBeTruthy();
  });

  it("shows the ApiError message", async () => {
    setup((cmd) => {
      if (cmd === "test_connection") throw "unauthorized";
      return null;
    });
    await userEvent.click(
      screen.getByRole("button", { name: "Test connection" }),
    );
    expect(await screen.findByText("unauthorized")).toBeTruthy();
  });

  it("hides the PAT form for azcli", () => {
    setup(() => null, conn({ authMethod: "azcli" }));
    expect(screen.getByText("Uses your az login; no PAT needed")).toBeTruthy();
    expect(screen.queryByLabelText("Personal access token")).toBeNull();
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });

  it("hides a working secret behind Replace until asked", async () => {
    setup(() => null, conn({ authState: "ok" }));
    expect(screen.queryByLabelText("Personal access token")).toBeNull();
    await userEvent.click(
      screen.getByRole("button", { name: "Replace personal access token" }),
    );
    await userEvent.type(screen.getByLabelText("Personal access token"), "new");
    await userEvent.click(screen.getByRole("button", { name: "Save" }));

    expect(await screen.findByText("Saved")).toBeTruthy();
    expect(screen.queryByLabelText("Personal access token")).toBeNull();
  });

  it("disables Save when the keychain is unavailable", () => {
    setup(() => null, conn(), false);
    expect(
      (screen.getByRole("button", { name: "Save" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("requires a second click to clear", async () => {
    const calls = setup(() => null);
    await userEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(calls.some((c) => c.cmd === "clear_secret")).toBe(false);
    await userEvent.click(
      screen.getByRole("button", { name: "Confirm clear" }),
    );
    expect(await screen.findByText("Cleared")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "clear_secret")?.args).toEqual({
      connectionId: "conn-a",
    });
  });
});

describe("Connections initialEditId", () => {
  it("opens that connection's edit view on mount", async () => {
    mockIPC(() => null);
    render(
      <Connections
        connections={[conn()]}
        secretsNative
        initialEditId="conn-a"
      />,
    );
    expect(await screen.findByLabelText("Back to connections")).toBeTruthy();
    expect(screen.queryByLabelText("Add connection")).toBeNull();
  });

  it("shows the provider name, id, count heading and an accessible auth state", async () => {
    setup(
      (cmd) =>
        cmd === "list_providers"
          ? [{ kind: "ado", displayName: "Azure DevOps" }]
          : null,
      conn({ authState: "ok" }),
    );
    expect(await screen.findByText("Azure DevOps · conn-a")).toBeTruthy();
    expect(screen.getByRole("img", { name: "Auth state: ok" })).toBeTruthy();
    expect(screen.getByTestId("auth-state-conn-a").textContent).toBe("ok");
    expect(
      screen.getByRole("heading", { name: /connections\s*\[1\]/ }),
    ).toBeTruthy();
  });

  it("offers replace token only for secret auth", () => {
    setup(() => null, conn({ authState: "ok" }));
    expect(screen.getByRole("button", { name: /^Replace / }).textContent).toBe(
      "replace token",
    );
    cleanup();
    setup(() => null, conn({ authMethod: "azcli", authState: "ok" }));
    expect(screen.queryByRole("button", { name: /^Replace / })).toBeNull();
  });
});

describe("Connections events action", () => {
  it("opens the events panel in place of the list and goes back", async () => {
    setup((cmd) => {
      if (cmd === "list_providers")
        return [{ kind: "ado", displayName: "Azure DevOps" }];
      if (cmd === "get_event_types")
        return { provider: "ado", connectionId: "conn-a", types: [], pausedSources: [] };
      return null;
    });
    await userEvent.click(screen.getByRole("button", { name: "Events" }));
    expect(await screen.findByRole("heading", { name: /^events ·/ })).toBeTruthy();
    expect(screen.queryByLabelText("Add connection")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Back to connections" }));
    expect(await screen.findByLabelText("Add connection")).toBeTruthy();
  });
});
