import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Event, HookExplain, HookRunRecord } from "../api";
import { EventDetail } from "./EventDetail";

const event = {
  id: "e1",
  type: "pr.opened",
  connection: { id: "conn-a", provider: "ado" },
  occurredUtc: "2026-12-01T10:00:00Z",
  detectedUtc: "2026-12-01T10:00:00Z",
  severity: "info",
  level: "pane",
  title: "Add widget",
  subjectKey: "pr:1",
  actor: { kind: "human", id: "u1", displayName: "Alex Example" },
} as unknown as Event;

const explain: HookExplain[] = [
  {
    hook: "notify",
    enabled: true,
    matched: true,
    reason: "type matches",
    argv: ["echo", "hello world"],
    openUrl: null,
    error: null,
  },
];

const run = {
  id: 1,
  hook: "notify",
  eventId: "e1",
  startedUtc: "2026-12-01T10:00:00Z",
  finishedUtc: "2026-12-01T10:00:01Z",
  exitCode: 3,
  error: null,
  stderrTail: "bad thing",
} satisfies HookRunRecord;

function setup(
  opts: {
    preview?: Partial<HookExplain>;
    runFails?: boolean;
    previewGate?: Promise<void>;
  } = {},
) {
  const calls: string[] = [];
  const runArgs: unknown[] = [];
  let runs: HookRunRecord[] = [];
  mockIPC(async (cmd, args) => {
    calls.push(cmd);
    if (cmd === "list_hook_runs") return runs;
    if (cmd === "explain_hooks") return explain;
    if (cmd === "preview_run_now") {
      await opts.previewGate;
      return { ...explain[0], ...opts.preview };
    }
    if (cmd === "run_hook_now") {
      runArgs.push(args);
      if (opts.runFails) throw "AlreadyRunning";
      runs = [run];
      return run;
    }
    return null;
  });
  const view = render(<EventDetail event={event} onClose={() => {}} />);
  return Object.assign(calls, { runArgs, view });
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("EventDetail", () => {
  it("calls onClose from the header close button", async () => {
    const user = userEvent.setup();
    setup();
    const onClose = vi.fn();
    cleanup();
    render(<EventDetail event={event} onClose={onClose} />);
    await user.click(screen.getByRole("button", { name: "Close detail" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("makes the title a link that activates the record when the event has a url", async () => {
    const user = userEvent.setup();
    const calls = setup();
    cleanup();
    render(<EventDetail event={{ ...event, url: "https://example.com/1" }} onClose={() => {}} />);
    const link = screen.getByRole("button", { name: "Add widget" });
    expect(link.closest(".detail-header")).toBeTruthy();
    await user.click(link);
    await waitFor(() => expect(calls).toContain("activate_record"));
  });

  it("renders a plain title without a link when there is no url", () => {
    setup();
    expect(document.querySelector(".detail-header .detail-title")?.tagName).toBe("SPAN");
    expect(screen.queryByRole("button", { name: "Add widget" })).toBeNull();
  });

  it("shows raw JSON as text and the dry run", async () => {
    setup();
    expect(await screen.findByText("type matches")).toBeTruthy();
    expect(screen.getByText(/"subjectKey": "pr:1"/)).toBeTruthy();
    expect(screen.getByText(/echo\s+hello world/)).toBeTruthy();
  });

  it("confirms with the exact argv, runs, and shows the result", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(/echo\s+hello world/)).toBeTruthy();
    expect(within(dialog).getByText(/test copy/)).toBeTruthy();
    expect(calls).not.toContain("run_hook_now");
    expect(screen.getByRole("button", { name: "Run now notify" })).toHaveProperty("disabled", true);
    await user.click(within(dialog).getByRole("button", { name: "Run" }));
    expect(await screen.findByLabelText("Run result")).toBeTruthy();
    expect(calls.runArgs).toEqual([{ name: "notify", eventId: "e1" }]);
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Run now notify" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getAllByText(/exit 3/).length).toBeGreaterThan(1);
    expect(screen.getAllByText("bad thing").length).toBeGreaterThan(1);
  });

  it("pages hook runs with an explicit limit and load more", async () => {
    const user = userEvent.setup();
    const queries: Array<Record<string, unknown>> = [];
    const all = Array.from({ length: 21 }, (_, i) => ({ ...run, id: 100 - i, hook: `h${100 - i}` }));
    mockIPC(async (cmd, args) => {
      if (cmd === "list_hook_runs") {
        const q = (args as { query: { beforeId?: number | null; limit?: number } }).query;
        queries.push(q);
        const rows = all.filter((r) => q.beforeId == null || r.id < q.beforeId);
        return rows.slice(0, q.limit);
      }
      if (cmd === "explain_hooks") return [];
      return null;
    });
    render(<EventDetail event={event} onClose={() => {}} />);
    expect(await screen.findByText(/h100/)).toBeTruthy();
    expect(queries[0]).toMatchObject({ eventId: "e1", limit: 20 });
    expect(screen.queryByText(/h80/)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Load more" }));
    expect(await screen.findByText(/h80/)).toBeTruthy();
    expect(queries[1]).toMatchObject({ beforeId: 81, limit: 20 });
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("cancels on Escape without running", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    await screen.findByRole("dialog");
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls).not.toContain("run_hook_now");
  });

  it("ignores a preview that resolves after the selection changed", async () => {
    const user = userEvent.setup();
    let release: () => void = () => {};
    const previewGate = new Promise<void>((r) => {
      release = r;
    });
    const calls = setup({ previewGate });
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    calls.view.rerender(<EventDetail event={{ ...event, id: "e2" }} onClose={() => {}} />);
    release();
    await screen.findByText("type matches");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("does not offer Run when the preview has an error", async () => {
    const user = userEvent.setup();
    setup({ preview: { error: "no such hook" } });
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("no such hook")).toBeTruthy();
    expect(within(dialog).queryByRole("button", { name: "Run" })).toBeNull();
  });

  it("shows the run error from the backend", async () => {
    const user = userEvent.setup();
    setup({ runFails: true });
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Run" }));
    expect(await screen.findByText("AlreadyRunning")).toBeTruthy();
  });
});
