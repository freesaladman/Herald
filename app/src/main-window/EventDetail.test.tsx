import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Event, HookExplain, HookRunRecord, SubjectGroup } from "../api";
import { EventDetail, RunLine } from "./EventDetail";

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
    if (cmd === "list_hooks") return [];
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

function openSection(user: ReturnType<typeof userEvent.setup>, name: string) {
  return user.click(screen.getByRole("button", { name: new RegExp(name) }));
}

afterEach(() => {
  localStorage.clear();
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

  it("has no separate open button next to the title link", () => {
    setup();
    cleanup();
    render(<EventDetail event={{ ...event, url: "https://example.com/1" }} onClose={() => {}} />);
    expect(screen.queryByRole("button", { name: "open" })).toBeNull();
  });

  it("marks a finished run with no exit code as killed by signal only for run-type hooks", () => {
    const killed = { ...run, exitCode: null, error: null };
    const { rerender } = render(<RunLine run={killed} nullExitFails />);
    expect(screen.getByTitle("killed by signal").className).toContain("run-glyph-failed");
    rerender(<RunLine run={killed} />);
    expect(screen.queryByTitle("killed by signal")).toBeNull();
    expect(document.querySelector(".run-glyph-ok")).toBeTruthy();
    rerender(<RunLine run={{ ...killed, finishedUtc: null }} nullExitFails />);
    expect(document.querySelector(".run-glyph-failed")).toBeNull();
  });

  it("history marks null-exit runs failed only for run-type hooks, even when disabled", async () => {
    const user = userEvent.setup();
    const base = { enabled: true, on: [], match: {}, env: {}, catch_up: false, respect_snooze: true, include_test: false, detached: false, timeout_secs: 30, debounce_secs: 0 };
    const hooks = [
      { ...base, name: "runner", run: { argv: ["x"] } },
      { ...base, name: "off-runner", enabled: false, run: { argv: ["x"] } },
      { ...base, name: "opener", action: "open-url" },
    ];
    const rows = ["runner", "off-runner", "opener", "gone"].map((hook, i) => ({
      ...run,
      id: i + 1,
      hook,
      exitCode: null,
      stderrTail: null,
    }));
    mockIPC(async (cmd) => {
      if (cmd === "list_hook_runs") return rows;
      if (cmd === "list_hooks") return hooks;
      if (cmd === "explain_hooks") return [];
      return null;
    });
    render(<EventDetail event={event} onClose={() => {}} />);
    await openSection(user, "hook runs");
    await waitFor(() => expect(document.querySelectorAll(".run-glyph-failed")).toHaveLength(2));
    const glyphOf = (name: string) =>
      screen.getByText(new RegExp(`^${name} \\|`)).querySelector(".run-glyph")?.className ?? "";
    expect(glyphOf("runner")).toContain("run-glyph-failed");
    expect(glyphOf("off-runner")).toContain("run-glyph-failed");
    expect(glyphOf("opener")).toContain("run-glyph-ok");
    expect(glyphOf("gone")).toContain("run-glyph-ok");
  });

  it("renders a plain title without a link when there is no url", () => {
    setup();
    expect(document.querySelector(".detail-header .detail-title")?.tagName).toBe("SPAN");
    expect(screen.queryByRole("button", { name: "Add widget" })).toBeNull();
  });

  it("shows raw JSON as text and the dry run", async () => {
    const user = userEvent.setup();
    setup();
    await openSection(user, "dry run");
    await openSection(user, "raw json");
    expect(await screen.findByText("type matches")).toBeTruthy();
    expect(screen.getByText(/"subjectKey": "pr:1"/)).toBeTruthy();
    expect(screen.getByText(/echo\s+hello world/)).toBeTruthy();
  });

  it("confirms with the exact argv, runs, and shows the result", async () => {
    const user = userEvent.setup();
    const calls = setup();
    await openSection(user, "dry run");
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
    await openSection(user, "hook runs");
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
      if (cmd === "list_hooks") return [];
      return null;
    });
    render(<EventDetail event={event} onClose={() => {}} />);
    await openSection(user, "hook runs");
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
    await openSection(user, "dry run");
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
    await openSection(user, "dry run");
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
    await openSection(user, "dry run");
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("no such hook")).toBeTruthy();
    expect(within(dialog).queryByRole("button", { name: "Run" })).toBeNull();
  });

  it("shows the run error from the backend", async () => {
    const user = userEvent.setup();
    setup({ runFails: true });
    await openSection(user, "dry run");
    await user.click(await screen.findByRole("button", { name: "Run now notify" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Run" }));
    expect(await screen.findByText("AlreadyRunning")).toBeTruthy();
  });

  describe("group panel", () => {
    const latestRow = (id: string, title: string) => ({ ...event, id, title });
    const group = {
      subjectKey: "pr:1",
      count: 3,
      unviewed: 2,
      firstUtc: "2026-12-01T09:00:00Z",
      lastUtc: "2026-12-01T10:00:00Z",
      maxSeq: 3,
      latest: event,
    } as unknown as SubjectGroup;

    function groupSetup(g: SubjectGroup, connection: string | null = "conn-g", pages?: unknown[][]) {
      const queries: Array<Record<string, unknown>> = [];
      const marked: unknown[] = [];
      mockIPC(async (cmd, args) => {
        if (cmd === "query_events") {
          const a = args as { query: Record<string, unknown>; limit: number };
          queries.push(a as unknown as Record<string, unknown>);
          if (a.query.unviewedOnly && pages) return pages.shift() ?? [];
          if (a.query.unviewedOnly) return [latestRow("u1", "A"), latestRow("u2", "B")];
          return [latestRow("n2", "Newest one"), latestRow("n1", "Older one")];
        }
        if (cmd === "mark_viewed") {
          marked.push(args);
          return null;
        }
        if (cmd === "list_hook_runs" || cmd === "explain_hooks") return [];
        return null;
      });
      const view = render(
        <EventDetail event={event} group={g} connection={connection} onClose={() => {}} />,
      );
      return { queries, marked, view };
    }

    it("marks the group's unviewed events viewed, then hides the button", async () => {
      const user = userEvent.setup();
      const { queries, marked } = groupSetup(group);
      await user.click(await screen.findByRole("button", { name: "mark viewed" }));
      await waitFor(() => expect(marked).toEqual([{ ids: ["u1", "u2"] }]));
      expect(queries).toContainEqual({
        query: { connection: "conn-g", subjectKey: "pr:1", unviewedOnly: true },
        before: null,
        limit: 500,
      });
      expect(screen.queryByRole("button", { name: "mark viewed" })).toBeNull();
    });

    it("pages mark viewed until a short page", async () => {
      const user = userEvent.setup();
      const full = Array.from({ length: 500 }, (_, i) => latestRow(`f${i}`, "x"));
      const { marked } = groupSetup(group, "conn-g", [full, [latestRow("last", "y")]]);
      await user.click(await screen.findByRole("button", { name: "mark viewed" }));
      await waitFor(() => expect(marked).toHaveLength(2));
      expect((marked[0] as { ids: string[] }).ids).toHaveLength(500);
      expect(marked[1]).toEqual({ ids: ["last"] });
    });

    it("keeps the button and says more remain when the page cap is hit", async () => {
      const user = userEvent.setup();
      const full = () => Array.from({ length: 500 }, (_, i) => latestRow(`f${i}`, "x"));
      const { marked } = groupSetup(group, "conn-g", Array.from({ length: 20 }, full));
      await user.click(await screen.findByRole("button", { name: "mark viewed" }));
      await waitFor(() => expect(marked).toHaveLength(20));
      expect(await screen.findByText("more remain, click again")).toBeTruthy();
      expect(screen.getByRole("button", { name: "mark viewed" })).toBeTruthy();
    });

    it("shows the button again when the group gains unviewed events after marking", async () => {
      const user = userEvent.setup();
      const { marked, view } = groupSetup(group);
      await user.click(await screen.findByRole("button", { name: "mark viewed" }));
      await waitFor(() => expect(marked).toHaveLength(1));
      await waitFor(() => expect(screen.queryByRole("button", { name: "mark viewed" })).toBeNull());
      const next = { ...group, maxSeq: 4, unviewed: 1 } as SubjectGroup;
      view.rerender(<EventDetail event={event} group={next} connection="conn-g" onClose={() => {}} />);
      expect(await screen.findByRole("button", { name: "mark viewed" })).toBeTruthy();
    });

    it("sends no connection filter in the all view", async () => {
      const user = userEvent.setup();
      const { queries, marked } = groupSetup(group, null);
      await user.click(await screen.findByRole("button", { name: "mark viewed" }));
      await waitFor(() => expect(marked).toHaveLength(1));
      expect(queries.length).toBeGreaterThan(1);
      for (const q of queries) {
        expect(q).toHaveProperty("query.subjectKey", "pr:1");
        expect(q).not.toHaveProperty("query.connection");
      }
    });

    it("hides mark viewed when the group has nothing unviewed", async () => {
      groupSetup({ ...group, unviewed: 0 });
      await screen.findByText("Newest one");
      expect(screen.queryByRole("button", { name: "mark viewed" })).toBeNull();
    });

    it("lists the latest events of the group, newest first", async () => {
      const { queries } = groupSetup(group);
      const list = await screen.findByLabelText("Latest in this group");
      const items = within(list).getAllByRole("listitem");
      expect(items[0].textContent).toContain("Newest one");
      expect(items[1].textContent).toContain("Older one");
      expect(queries[0]).toMatchObject({
        query: { connection: "conn-g", subjectKey: "pr:1" },
        limit: 10,
      });
    });
  });

  it("keeps sections closed by default and remembers opening in localStorage", async () => {
    const user = userEvent.setup();
    setup();
    expect(screen.queryByText(/"subjectKey": "pr:1"/)).toBeNull();
    const head = screen.getByRole("button", { name: /raw json/ });
    expect(head.getAttribute("aria-expanded")).toBe("false");
    await user.click(head);
    expect(screen.getByText(/"subjectKey": "pr:1"/)).toBeTruthy();
    expect(localStorage.getItem("herald.detail.rawJson")).toBe("1");
    cleanup();
    render(<EventDetail event={event} onClose={() => {}} />);
    expect(screen.getByText(/"subjectKey": "pr:1"/)).toBeTruthy();
  });
});
