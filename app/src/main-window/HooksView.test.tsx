import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { HookConfig, HookRunRecord } from "../api";
import { HooksView } from "./HooksView";

function hook(name: string, over: Partial<HookConfig> = {}): HookConfig {
  return {
    name,
    enabled: true,
    on: ["pr.*"],
    run: { default: ["echo", "hello world"] },
    match: {},
    env: {},
    catch_up: false,
    respect_snooze: true,
    include_test: false,
    detached: false,
    timeout_secs: 30,
    debounce_secs: 0,
    ...over,
  };
}

function runRec(id: number): HookRunRecord {
  return {
    id,
    hook: "notify",
    eventId: `e${id}`,
    startedUtc: "2026-12-01T10:00:00Z",
    finishedUtc: "2026-12-01T10:00:01Z",
    exitCode: id === 25 ? 3 : 0,
    error: null,
    stderrTail: id === 25 ? "bad thing" : null,
  };
}

function setup(opts: { writeError?: string } = {}) {
  const calls: Array<{ cmd: string; args: unknown }> = [];
  let hooks = [hook("notify"), hook("open", { action: "open-url", run: null })];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    if (cmd === "list_hooks") return hooks;
    if (cmd === "set_hook_enabled") {
      if (opts.writeError) throw opts.writeError;
      const a = args as { name: string; enabled: boolean };
      hooks = hooks.map((h) =>
        h.name === a.name ? { ...h, enabled: a.enabled } : h,
      );
      return null;
    }
    if (cmd === "remove_hook") {
      const a = args as { name: string };
      hooks = hooks.filter((h) => h.name !== a.name);
      return null;
    }
    if (cmd === "list_hook_runs") {
      const q = (args as { query: { beforeId: number | null; limit: number } })
        .query;
      const first = q.beforeId ?? 41;
      return Array.from({ length: q.beforeId === null ? 20 : 5 }, (_, i) =>
        runRec(first - 1 - i),
      );
    }
    return null;
  });
  const view = render(
    <HooksView configErrors={[{ path: "hooks[2]", message: "bad glob" }]} />,
  );
  const drop = (name: string) => {
    hooks = hooks.filter((h) => h.name !== name);
  };
  return Object.assign(calls, { view, drop });
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("HooksView", () => {
  it("lists hooks and shows config errors", async () => {
    setup();
    expect(await screen.findByText("notify")).toBeTruthy();
    expect(screen.getByText("echo hello world")).toBeTruthy();
    expect(screen.getByText("open-url")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("hooks[2]: bad glob");
  });

  it("toggles enabled and reloads; shows write errors inline", async () => {
    const user = userEvent.setup();
    const calls = setup();
    const box = await screen.findByRole("checkbox", { name: "Enable notify" });
    await user.click(box);
    await waitFor(() =>
      expect(
        (screen.getByRole("checkbox", { name: "Enable notify" }) as HTMLInputElement).checked,
      ).toBe(false),
    );
    expect(calls.find((c) => c.cmd === "set_hook_enabled")?.args).toEqual({
      name: "notify",
      enabled: false,
    });
  });

  it("shows the backend message when a write fails", async () => {
    const user = userEvent.setup();
    setup({ writeError: "hooks[0]: invalid" });
    await user.click(await screen.findByRole("checkbox", { name: "Enable notify" }));
    expect(await screen.findByText("hooks[0]: invalid")).toBeTruthy();
  });

  it("deletes only after confirm; Escape cancels and refocuses", async () => {
    const user = userEvent.setup();
    const calls = setup();
    const opener = await screen.findByRole("button", { name: "Delete notify" });
    await user.click(opener);
    const dialog = await screen.findByRole("dialog");
    expect(document.activeElement).toBe(
      within(dialog).getByRole("button", { name: "Cancel" }),
    );
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls.some((c) => c.cmd === "remove_hook")).toBe(false);
    expect(document.activeElement).toBe(opener);

    await user.click(opener);
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }),
    );
    await waitFor(() => expect(screen.queryByText("notify")).toBeNull());
    expect(calls.find((c) => c.cmd === "remove_hook")?.args).toEqual({ name: "notify" });
  });

  it("pages run history by beforeId", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Runs notify" }));
    expect(await screen.findByText(/event e25 /)).toBeTruthy();
    expect(screen.getByText("bad thing")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Load more" }));
    await waitFor(() =>
      expect(screen.getAllByText(/event e/).length).toBe(25),
    );
    const runs = calls.filter((c) => c.cmd === "list_hook_runs");
    expect(runs[1].args).toEqual({
      query: { hook: "notify", beforeId: 21, limit: 20 },
    });
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("opens the editor for add and edit", async () => {
    const user = userEvent.setup();
    setup();
    await user.click(await screen.findByRole("button", { name: "Add hook" }));
    expect(screen.getByRole("group", { name: "New hook" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await user.click(screen.getByRole("button", { name: "Edit open" }));
    expect(screen.getByRole("group", { name: "Edit hook open" })).toBeTruthy();
  });

  it("keeps the original name when the edited hook vanishes, and locks its row", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Edit notify" }));
    expect(screen.getByRole("checkbox", { name: "Enable notify" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Delete notify" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("checkbox", { name: "Enable open" })).toHaveProperty("disabled", false);
    calls.drop("notify");
    calls.view.rerender(<HooksView configErrors={[]} />);
    await waitFor(() => expect(screen.queryByRole("checkbox", { name: "Enable notify" })).toBeNull());
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    expect((calls.find((c) => c.cmd === "save_hook")?.args as { originalName: string }).originalName).toBe("notify");
  });

  it("does not open a second editor over an open one", async () => {
    const user = userEvent.setup();
    setup();
    await user.click(await screen.findByRole("button", { name: "Edit notify" }));
    expect(screen.getByRole("button", { name: "Add hook" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Edit open" })).toHaveProperty("disabled", true);
    expect(screen.getAllByRole("group", { name: /hook/i }).length).toBe(1);
  });
});
