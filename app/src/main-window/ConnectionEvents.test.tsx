import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { EventTypes } from "../api";
import { ConnectionEvents } from "./ConnectionEvents";

const catalogue = (over: Partial<EventTypes> = {}): EventTypes => ({
  provider: "ado",
  connectionId: "conn-a",
  pausedSources: [],
  types: [
    {
      type: "branch.pushed",
      category: "code",
      sources: ["branches"],
      setting: null,
      defaultLevel: "pane",
      ruleCount: 0,
      stored: 2,
    },
    {
      type: "pr.created",
      category: "code",
      sources: ["prs"],
      setting: "alert",
      defaultLevel: "pane",
      ruleCount: 0,
      stored: 0,
    },
  ],
  ...over,
});

function setup(
  opts: { data?: EventTypes; saveError?: string; loadError?: string } = {},
) {
  const calls: Array<{ cmd: string; args: unknown }> = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    if (cmd === "get_event_types") {
      if (opts.loadError) throw opts.loadError;
      return opts.data ?? catalogue();
    }
    if (cmd === "set_connection_events" && opts.saveError) throw opts.saveError;
    return null;
  });
  const onClose = vi.fn();
  render(
    <ConnectionEvents
      connectionId="conn-a"
      provider="ado"
      providerName="Azure DevOps"
      onClose={onClose}
    />,
  );
  return { calls, onClose };
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("ConnectionEvents", () => {
  it("loads the catalogue and keeps save disabled until something changes", async () => {
    const { calls } = setup();
    expect(await screen.findByText("branch.pushed")).toBeTruthy();
    expect(
      screen.getByRole("heading", { name: "events · Azure DevOps · conn-a" }),
    ).toBeTruthy();
    expect(calls.find((c) => c.cmd === "get_event_types")?.args).toEqual({
      provider: "ado",
      connectionId: "conn-a",
    });
    expect(
      (screen.getByRole("button", { name: "save" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("saves the edited map and reloads the catalogue", async () => {
    const { calls } = setup();
    await screen.findByText("branch.pushed");
    await userEvent.click(
      screen
        .getByRole("radiogroup", { name: "Level for branch.pushed" })
        .querySelectorAll("button")[0],
    );
    await userEvent.click(screen.getByRole("button", { name: "save" }));

    await vi.waitFor(() =>
      expect(calls.filter((c) => c.cmd === "get_event_types").length).toBe(2),
    );
    expect(calls.find((c) => c.cmd === "set_connection_events")?.args).toEqual({
      id: "conn-a",
      events: { "branch.pushed": "off", "pr.created": "alert" },
    });
  });

  it("shows the error when saving fails", async () => {
    setup({ saveError: "config is read-only" });
    await screen.findByText("branch.pushed");
    await userEvent.click(
      screen.getByRole("button", { name: "all off in code" }),
    );
    await userEvent.click(screen.getByRole("button", { name: "save" }));
    expect(await screen.findByText("config is read-only")).toBeTruthy();
  });

  it("shows a load error", async () => {
    setup({ loadError: "no such connection" });
    expect(await screen.findByText("no such connection")).toBeTruthy();
  });

  it("lists paused sources", async () => {
    setup({ data: catalogue({ pausedSources: ["branches", "prs"] }) });
    expect(
      await screen.findByText("Polling paused: branches, prs"),
    ).toBeTruthy();
  });

  it("calls onClose from the back button", async () => {
    const { onClose } = setup();
    await userEvent.click(
      await screen.findByRole("button", { name: "Back to connections" }),
    );
    expect(onClose).toHaveBeenCalled();
  });

  it("cancel is always enabled, discards edits and closes", async () => {
    const { calls, onClose } = setup();
    await screen.findByText("branch.pushed");
    const cancel = screen.getByRole("button", {
      name: "cancel",
    }) as HTMLButtonElement;
    expect(cancel.disabled).toBe(false);
    await userEvent.click(
      screen.getByRole("button", { name: "all off in code" }),
    );
    await userEvent.click(cancel);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(calls.some((c) => c.cmd === "set_connection_events")).toBe(false);
  });

  it("calls onClose on Escape", async () => {
    const { onClose } = setup();
    await screen.findByRole("button", { name: "Back to connections" });
    await userEvent.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
