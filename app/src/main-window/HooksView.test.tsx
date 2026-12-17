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

function setup(
  opts: {
    writeError?: string;
    lastRuns?: HookRunRecord[];
    configError?: string;
  } = {},
) {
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
    if (cmd === "list_hook_last_runs") return opts.lastRuns ?? [];
    if (cmd === "open_config_file") {
      if (opts.configError) throw opts.configError;
      return null;
    }
    if (cmd === "get_event") {
      const id = (args as { id: string }).id;
      return id === "e40" ? { id, title: "Build failed on repo-alpha" } : null;
    }
    if (cmd === "list_hook_runs") {
      const q = (args as { query: { hook: string | null; beforeId: number | null; limit: number } })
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
    await user.click(await screen.findByRole("button", { name: "Disable notify" }));
    expect(await screen.findByRole("button", { name: "Enable notify" })).toBeTruthy();
    expect(calls.find((c) => c.cmd === "set_hook_enabled")?.args).toEqual({
      name: "notify",
      enabled: false,
    });
  });

  it("shows the backend message when a write fails", async () => {
    const user = userEvent.setup();
    setup({ writeError: "hooks[0]: invalid" });
    await user.click(await screen.findByRole("button", { name: "Disable notify" }));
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

  it("pages the runs list by beforeId", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Load more" }));
    await waitFor(() =>
      expect(screen.getAllByText(/^notify \u2190 /).length).toBe(25),
    );
    const runs = calls.filter((c) => c.cmd === "list_hook_runs");
    expect(runs[runs.length - 1].args).toEqual({
      query: { hook: null, beforeId: 21, limit: 20 },
    });
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("pages with the selected hook in the query", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Select open" }));
    await waitFor(() =>
      expect(screen.getAllByText(/^notify \u2190 /).length).toBe(20),
    );
    await user.click(await screen.findByRole("button", { name: "Load more" }));
    await waitFor(() => {
      const runs = calls.filter((c) => c.cmd === "list_hook_runs");
      expect(runs[runs.length - 1].args).toEqual({
        query: { hook: "open", beforeId: 21, limit: 20 },
      });
    });
  });

  it("marks a signal-killed run-hook run failed in RUNS, but not an action hook run", async () => {
    mockIPC((cmd) => {
      if (cmd === "list_hooks") return [hook("notify"), hook("open", { action: "open-url", run: null })];
      if (cmd === "list_hook_runs")
        return [
          { ...runRec(2), hook: "notify", eventId: "ea", exitCode: null },
          { ...runRec(1), hook: "open", eventId: "eb", exitCode: null },
        ];
      if (cmd === "list_hook_last_runs") return [];
      return null;
    });
    render(<HooksView />);
    const killed = (await screen.findByText("notify \u2190 ea")).closest(".run-row") as HTMLElement;
    expect(killed.className).toContain("run-failed");
    expect(within(killed).getByTitle("killed by signal")).toBeTruthy();
    const fine = screen.getByText("open \u2190 eb").closest(".run-row") as HTMLElement;
    expect(fine.className).toContain("run-ok");
    expect(within(fine).queryByTitle("killed by signal")).toBeNull();
  });

  it("drops a slow page for a hook that is no longer selected", async () => {
    const user = userEvent.setup();
    let release = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    mockIPC(async (cmd, args) => {
      if (cmd === "list_hooks") return [hook("alpha"), hook("beta")];
      if (cmd === "list_hook_runs") {
        const q = (args as { query: { hook: string | null } }).query;
        if (q.hook === "alpha") {
          await gate;
          return [{ ...runRec(1), hook: "alpha", eventId: "ea" }];
        }
        if (q.hook === "beta") return [{ ...runRec(2), hook: "beta", eventId: "eb" }];
        return [];
      }
      if (cmd === "list_hook_last_runs") return [];
      return null;
    });
    render(<HooksView />);
    await user.click(await screen.findByRole("button", { name: "Select alpha" }));
    await user.click(screen.getByRole("button", { name: "Select beta" }));
    expect(await screen.findByText("beta \u2190 eb")).toBeTruthy();
    release();
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByText("alpha \u2190 ea")).toBeNull();
    expect(screen.getByText("beta \u2190 eb")).toBeTruthy();
  });

  it("re-enables Load more after a reload drops an in-flight page", async () => {
    const user = userEvent.setup();
    let release = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    let enabled = true;
    mockIPC(async (cmd, args) => {
      if (cmd === "list_hooks") return [hook("notify")];
      if (cmd === "set_hook_enabled") {
        enabled = !enabled;
        return null;
      }
      if (cmd === "list_hook_runs") {
        const q = (args as { query: { beforeId: number | null } }).query;
        if (q.beforeId !== null) await gate;
        return Array.from({ length: 20 }, (_, i) => runRec(100 - i));
      }
      return [];
    });
    render(<HooksView />);
    const more = await screen.findByRole("button", { name: "Load more" });
    await user.click(more);
    expect((more as HTMLButtonElement).disabled).toBe(true);
    await user.click(screen.getByRole("button", { name: "Disable notify" }));
    expect(enabled).toBe(false);
    release();
    await waitFor(() =>
      expect(
        (screen.getByRole("button", { name: "Load more" }) as HTMLButtonElement).disabled,
      ).toBe(false),
    );
  });

  it("treats a null exit as failed for run hooks but not action hooks", async () => {
    const at = new Date(Date.now() - 150_000).toISOString();
    const base = {
      eventId: "e1",
      startedUtc: at,
      finishedUtc: at,
      exitCode: null,
      error: null,
      stderrTail: null,
    };
    setup({
      lastRuns: [
        { ...base, id: 1, hook: "notify" },
        { ...base, id: 2, hook: "open" },
      ],
    });
    expect(await screen.findByText(/^\u2717 failed 2m ago$/)).toBeTruthy();
    expect(screen.getByText(/^\u2713 2m ago$/)).toBeTruthy();
  });

  it("opens the editor for add and edit", async () => {
    const user = userEvent.setup();
    setup();
    await user.click(await screen.findByRole("button", { name: "Add hook" }));
    expect(screen.getByRole("group", { name: "New hook" })).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "cancel" }));
    await user.click(screen.getByRole("button", { name: "Edit open" }));
    expect(screen.getByRole("group", { name: "Edit hook open" })).toBeTruthy();
  });

  it("keeps the original name when the edited hook vanishes, and locks its row", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Edit notify" }));
    expect(screen.getByRole("button", { name: "Disable notify" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Delete notify" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Disable open" })).toHaveProperty("disabled", false);
    calls.drop("notify");
    calls.view.rerender(<HooksView configErrors={[]} />);
    await waitFor(() => expect(screen.queryByRole("button", { name: "Disable notify" })).toBeNull());
    await user.click(screen.getByRole("button", { name: "save hook" }));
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

  it("shows the page heading without a count summary", async () => {
    setup();
    expect(await screen.findByRole("heading", { name: "hooks" })).toBeTruthy();
    expect(screen.queryByText(/\d+ on/)).toBeNull();
  });

  it("derives each card status from the last run, disabled first", async () => {
    const base = {
      eventId: "e1",
      startedUtc: new Date(Date.now() - 150_000).toISOString(),
      finishedUtc: new Date(Date.now() - 149_000).toISOString(),
      exitCode: 0,
      error: null,
      stderrTail: null,
    };
    setup({
      lastRuns: [
        { ...base, id: 1, hook: "notify" },
        { ...base, id: 2, hook: "open", exitCode: 2 },
      ],
    });
    expect(await screen.findByText(/^\u2713 2m ago$/)).toBeTruthy();
    const failed = screen.getByText(/^\u2717 failed 2m ago$/);
    expect(failed.closest(".hook-card")?.className).toContain("hook-failed");
  });

  it("shows started, never ran and disabled statuses", async () => {
    const user = userEvent.setup();
    setup({
      lastRuns: [
        {
          id: 3,
          hook: "notify",
          eventId: "e1",
          startedUtc: new Date(Date.now() - 3_600_000).toISOString(),
          finishedUtc: null,
          exitCode: null,
          error: null,
          stderrTail: null,
        },
      ],
    });
    expect(await screen.findByText("started 1h ago")).toBeTruthy();
    expect(screen.getByText("\u2013 never ran")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Disable notify" }));
    expect(await screen.findByText("\u25CB disabled")).toBeTruthy();
    expect(screen.queryByText("started 1h ago")).toBeNull();
  });

  it("opens the config file and shows its error", async () => {
    const user = userEvent.setup();
    const calls = setup({ configError: "no editor" });
    await user.click(await screen.findByRole("button", { name: "open config" }));
    expect(await screen.findByText("no editor")).toBeTruthy();
    expect(calls.some((c) => c.cmd === "open_config_file")).toBe(true);
  });

  it("filters runs to the selected card and clears on a second click", async () => {
    const user = userEvent.setup();
    const calls = setup();
    const pick = await screen.findByRole("button", { name: "Select open" });
    await user.click(pick);
    expect(pick.getAttribute("aria-pressed")).toBe("true");
    await waitFor(() => {
      const runs = calls.filter((c) => c.cmd === "list_hook_runs");
      expect(runs[runs.length - 1].args).toEqual({
        query: { hook: "open", beforeId: null, limit: 20 },
      });
    });
    await user.click(pick);
    expect(pick.getAttribute("aria-pressed")).toBe("false");
    await waitFor(() => {
      const runs = calls.filter((c) => c.cmd === "list_hook_runs");
      expect((runs[runs.length - 1].args as { query: { hook: unknown } }).query.hook).toBeNull();
    });
  });

  it("resolves event titles with an id fallback and shows stderr on expand", async () => {
    const user = userEvent.setup();
    setup();
    expect(await screen.findByText("notify \u2190 Build failed on repo-alpha")).toBeTruthy();
    expect(screen.getByText("notify \u2190 e39")).toBeTruthy();
    expect(screen.queryByText("bad thing")).toBeNull();
    await user.click(screen.getByText("notify \u2190 e25"));
    expect(await screen.findByText("bad thing")).toBeTruthy();
  });
});

describe("HooksView test link", () => {
  function testSetup(
    opts: { match?: unknown; runError?: string; gate?: Promise<void> } = {},
  ) {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC(async (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "list_hooks") return [hook("notify")];
      if (cmd === "last_hook_match")
        return "match" in opts ? opts.match : { id: "e7", title: "Build failed on repo-alpha" };
      if (cmd === "preview_run_now")
        return {
          hook: "notify",
          enabled: true,
          matched: true,
          reason: null,
          argv: ["echo", "hello world"],
          openUrl: null,
          error: null,
        };
      if (cmd === "run_hook_now") {
        if (opts.gate) await opts.gate;
        if (opts.runError) throw opts.runError;
        return { ...runRec(1), hook: "notify", eventId: "e7" };
      }
      if (cmd === "list_hook_last_runs" || cmd === "list_hook_runs") return [];
      return null;
    });
    const view = render(<HooksView />);
    return Object.assign(calls, { view });
  }
  const count = (calls: Array<{ cmd: string }>, cmd: string) =>
    calls.filter((c) => c.cmd === cmd).length;

  it("says when no event matched in the last 7 days", async () => {
    const user = userEvent.setup();
    const calls = testSetup({ match: null });
    await user.click(await screen.findByRole("button", { name: "Test notify" }));
    expect(await screen.findByText("no matching event in the last 7 days")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "last_hook_match")?.args).toEqual({
      name: "notify",
      sinceHours: 168,
    });
    expect(count(calls, "preview_run_now")).toBe(0);
  });

  it("previews, confirms, runs and refreshes status and runs", async () => {
    const user = userEvent.setup();
    const calls = testSetup();
    await user.click(await screen.findByRole("button", { name: "Test notify" }));
    expect(await screen.findByText("Run notify on Build failed on repo-alpha")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "preview_run_now")?.args).toEqual({
      name: "notify",
      eventId: "e7",
    });
    expect(within(screen.getByRole("dialog")).getByText(/echo\s+hello world/)).toBeTruthy();
    const lastBefore = count(calls, "list_hook_last_runs");
    const runsBefore = count(calls, "list_hook_runs");
    await user.click(screen.getByRole("button", { name: "Run" }));
    const result = await screen.findByLabelText("Run result");
    expect(result.textContent).toContain("exit 0");
    expect(calls.find((c) => c.cmd === "run_hook_now")?.args).toEqual({
      name: "notify",
      eventId: "e7",
    });
    await waitFor(() => {
      expect(count(calls, "list_hook_last_runs")).toBeGreaterThan(lastBefore);
      expect(count(calls, "list_hook_runs")).toBeGreaterThan(runsBefore);
    });
  });

  it("keeps an open test confirm across equal configErrors, clears it on a change", async () => {
    const user = userEvent.setup();
    const calls = testSetup();
    const err = { path: "hooks[2]", message: "bad glob" };
    calls.view.rerender(<HooksView configErrors={[err]} />);
    await user.click(await screen.findByRole("button", { name: "Test notify" }));
    await screen.findByRole("dialog");
    calls.view.rerender(<HooksView configErrors={[{ ...err }]} />);
    expect(screen.getByRole("dialog")).toBeTruthy();
    calls.view.rerender(<HooksView configErrors={[{ ...err, message: "other" }]} />);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("cancel does not run and returns focus to the link", async () => {
    const user = userEvent.setup();
    const calls = testSetup();
    const link = await screen.findByRole("button", { name: "Test notify" });
    await user.click(link);
    await user.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(count(calls, "run_hook_now")).toBe(0);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(link);
  });

  it("shows a run error inline", async () => {
    const user = userEvent.setup();
    testSetup({ runError: "That hook no longer exists." });
    await user.click(await screen.findByRole("button", { name: "Test notify" }));
    await user.click(await screen.findByRole("button", { name: "Run" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "That hook no longer exists.",
    );
  });

  it("disables test while a run is in flight", async () => {
    const user = userEvent.setup();
    let release = () => {};
    const gate = new Promise<void>((r) => {
      release = r;
    });
    testSetup({ gate });
    const link = await screen.findByRole("button", { name: "Test notify" });
    await user.click(link);
    await user.click(await screen.findByRole("button", { name: "Run" }));
    expect((link as HTMLButtonElement).disabled).toBe(true);
    release();
    await screen.findByLabelText("Run result");
    await waitFor(() => expect((link as HTMLButtonElement).disabled).toBe(false));
  });
});
