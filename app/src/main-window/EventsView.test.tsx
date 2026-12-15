import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import {
  EVENT_EVENTS_APPENDED,
  EVENT_UNVIEWED_CHANGED,
  type Event,
  type EventCursor,
  type EventQuery,
  type SubjectGroup,
  type UiState,
} from "../api";
import { EventsView } from "./EventsView";

function ev(id: string, seq: number, over: Partial<Event> = {}): Event {
  return {
    id,
    type: "pr.opened",
    connection: { id: "conn-a", provider: "ado" },
    occurredUtc: "2026-12-01T10:00:00Z",
    detectedUtc: "2026-12-01T10:00:00Z",
    inferred: false,
    catchUp: false,
    test: false,
    severity: "info",
    actor: { kind: "human", id: "u1", displayName: "Alex Example" },
    alert: false,
    level: "pane",
    viaGroup: false,
    title: `Title ${id}`,
    subjectKey: `pr:${id}`,
    repo: { id: "r", name: "repo-alpha" } as Event["repo"],
    pr: { id: 7 } as Event["pr"],
    seq,
    ...over,
  };
}

function group(id: string, seq: number, count = 2, unviewed = 1): SubjectGroup {
  return {
    subjectKey: `pr:${id}`,
    count,
    unviewed,
    firstUtc: "2026-12-01T09:00:00Z",
    lastUtc: "2026-12-01T10:00:00Z",
    maxSeq: seq,
    latest: ev(id, seq),
  };
}

const ui = {
  connections: [
    { id: "conn-a", provider: "ado" },
    { id: "conn-b", provider: "sentry" },
  ],
} as unknown as UiState;

interface Calls {
  subjects: Array<{ query: EventQuery; offset: number }>;
  events: Array<{ query: EventQuery; before: EventCursor | null }>;
}

function setup(
  props: { initialConnection?: string } = {},
  subjects: (offset: number) => SubjectGroup[] = () => [group("1", 5)],
  fail = false,
  pageEvents: (query: EventQuery) => Event[] = () => [ev("1a", 4), ev("1b", 3)],
) {
  const calls: Calls = { subjects: [], events: [] };
  mockIPC(
    (cmd, args) => {
      const a = args as Record<string, unknown>;
      if (cmd === "get_ui_state") return ui;
      if (cmd === "distinct_values") {
        return a.path === "repo.name"
          ? [{ value: "repo-alpha", count: 3 }]
          : [{ value: "pr.opened", count: 3 }];
      }
      if (cmd === "query_subjects") {
        if (fail) throw "boom";
        calls.subjects.push({
          query: a.query as EventQuery,
          offset: a.offset as number,
        });
        return subjects(a.offset as number);
      }
      if (cmd === "query_events") {
        calls.events.push({
          query: a.query as EventQuery,
          before: a.before as EventCursor | null,
        });
        return pageEvents(a.query as EventQuery);
      }
      return null;
    },
    { shouldMockEvents: true },
  );
  render(<EventsView {...props} />);
  return calls;
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("EventsView", () => {
  it("lists groups for the initial connection with provider columns", async () => {
    const calls = setup({ initialConnection: "conn-a" });
    expect(await screen.findByText("Title 1")).toBeTruthy();
    expect(screen.getByText("Branch")).toBeTruthy();
    expect(calls.subjects[0].query.connection).toBe("conn-a");
    expect(screen.getByRole("button", { name: "conn-a" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("chips refetch without any token box", async () => {
    const calls = setup();
    await screen.findByText("Title 1");
    expect(screen.queryByLabelText("Search events")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "alert" }));
    await userEvent.click(await screen.findByRole("button", { name: "pr.opened" }));
    expect((screen.getByLabelText("Filter") as HTMLInputElement).value).toBe("");
    await waitFor(() => {
      const q = calls.subjects[calls.subjects.length - 1]?.query;
      expect(q?.levels).toEqual(["alert"]);
      expect(q?.types).toEqual(["pr.opened"]);
    });
  });

  it("sends the filter box as plain text, even when it looks like a token", async () => {
    const calls = setup();
    await screen.findByText("Title 1");
    await userEvent.type(screen.getByLabelText("Filter"), "level:alert");
    await waitFor(() => {
      const q = calls.subjects[calls.subjects.length - 1]?.query;
      expect(q?.text).toBe("level:alert");
      expect(q?.levels).toBeUndefined();
    });
  });

  it("closes the detail with the button", async () => {
    setup();
    await userEvent.click(await screen.findByRole("button", { name: /Title 1/ }));
    await userEvent.click(await screen.findByText("Title 1a"));
    const mount = screen.getByTestId("event-detail-mount");
    expect(within(mount).getAllByText("Title 1a").length).toBeGreaterThan(0);
    await userEvent.click(screen.getByRole("button", { name: "Close detail" }));
    expect(within(mount).queryByText("Title 1a")).toBeNull();
    expect(within(mount).getByText("select an event")).toBeTruthy();
  });

  it("resizes panes from the keyboard and persists the size", async () => {
    localStorage.clear();
    setup();
    await screen.findByText("Title 1");
    const rail = screen.getByRole("separator", { name: "Resize connections" });
    expect(rail.getAttribute("aria-orientation")).toBe("vertical");
    expect(rail.getAttribute("aria-valuenow")).toBe("180");
    rail.focus();
    await userEvent.keyboard("{ArrowRight}");
    expect(rail.getAttribute("aria-valuenow")).toBe("196");
    expect(localStorage.getItem("herald.main.railWidth")).toBe("196");
    await userEvent.keyboard("{ArrowLeft}{ArrowLeft}{ArrowLeft}");
    expect(rail.getAttribute("aria-valuenow")).toBe("148");
    await userEvent.keyboard("{ArrowLeft}{ArrowLeft}");
    expect(rail.getAttribute("aria-valuenow")).toBe("140");

    const detail = screen.getByRole("separator", { name: "Resize detail" });
    expect(detail.getAttribute("aria-orientation")).toBe("horizontal");
    detail.focus();
    await userEvent.keyboard("{ArrowUp}");
    expect(detail.getAttribute("aria-valuenow")).toBe("216");
    expect(localStorage.getItem("herald.main.detailHeight")).toBe("216");
    await userEvent.keyboard("{ArrowDown}");
    expect(detail.getAttribute("aria-valuenow")).toBe("200");
    localStorage.clear();
  });

  it("applies the scope dropdown as a field filter", async () => {
    const calls = setup({ initialConnection: "conn-a" });
    const select = await screen.findByLabelText("Repo");
    await screen.findByRole("option", { name: "repo-alpha (3)" });
    await userEvent.selectOptions(select, "repo-alpha");
    await waitFor(() =>
      expect(calls.subjects[calls.subjects.length - 1]?.query.fields).toEqual([
        { path: "repo.name", value: "repo-alpha" },
      ]),
    );
  });

  it("expands a group into its events scoped by subject key", async () => {
    const calls = setup();
    await userEvent.click(await screen.findByRole("button", { name: /Title 1/ }));
    expect(await screen.findByText("Title 1a")).toBeTruthy();
    expect(calls.events[0].query.subjectKey).toBe("pr:1");
    await userEvent.click(screen.getByText("Title 1a"));
    const mount = screen.getByTestId("event-detail-mount");
    expect(within(mount).getAllByText("Title 1a").length).toBeGreaterThan(0);
  });

  it("pages a group's events with the cursor of the last loaded event", async () => {
    const full = Array.from({ length: 50 }, (_, i) =>
      ev(`e${i}`, 100 - i, { occurredUtc: `2026-12-01T10:00:${String(59 - i).padStart(2, "0")}Z` }),
    );
    const calls = setup({}, undefined, false, () => full);
    await userEvent.click(await screen.findByRole("button", { name: /Title 1/ }));
    await userEvent.click(await screen.findByText("[load more events]"));
    await waitFor(() => expect(calls.events).toHaveLength(2));
    expect(calls.events[0].before).toBeNull();
    expect(calls.events[1].before).toEqual({ occurredUtc: "2026-12-01T10:00:10Z", seq: 51 });
  });

  it("pages groups with load more", async () => {
    const page = Array.from({ length: 50 }, (_, i) => group(`p${i}`, 100 - i));
    const calls = setup({}, (o) => (o === 0 ? page : [group("last", 1)]));
    await userEvent.click(await screen.findByRole("button", { name: "[load more]" }));
    expect(await screen.findByText("Title last")).toBeTruthy();
    expect(calls.subjects[1].offset).toBe(50);
  });

  it("refreshes on append at the top", async () => {
    let n = 0;
    setup({}, () => (n++, [group("1", 5)]));
    await screen.findByText("Title 1");
    await act(async () => {
      await emit(EVENT_EVENTS_APPENDED, 6);
    });
    await waitFor(() => expect(n).toBe(2));
  });

  it("refreshes group unviewed counts when the unviewed count changes", async () => {
    let unviewed = 1;
    setup({}, () => [group("1", 5, 2, unviewed)]);
    await screen.findByText("Title 1");
    unviewed = 0;
    await act(async () => {
      await emit(EVENT_UNVIEWED_CHANGED, 0);
    });
    await waitFor(() => expect(screen.queryByText("1", { selector: "span" })).toBeNull());
  });

  it("counts only matching newer events in the pill once paged", async () => {
    const page = Array.from({ length: 50 }, (_, i) => group(`p${i}`, 100 - i));
    let matching = false;
    setup({ initialConnection: "conn-a" }, (o) => (o === 0 ? page : []), false, () =>
      matching ? [ev("n1", 5000), ev("n2", 101), ev("old", 90)] : [],
    );
    await screen.findByText("Title p0");
    await userEvent.click(screen.getByRole("button", { name: "[load more]" }));
    await act(async () => {
      await emit(EVENT_EVENTS_APPENDED, 5000);
    });
    await new Promise((r) => setTimeout(r, 450));
    expect(screen.queryByRole("button", { name: /new$/ })).toBeNull();
    matching = true;
    await act(async () => {
      await emit(EVENT_EVENTS_APPENDED, 5001);
    });
    expect(await screen.findByRole("button", { name: "2 new" })).toBeTruthy();
  });

  it("baselines the pill on the group's max seq, not its newest-occurred event", async () => {
    const page = Array.from({ length: 50 }, (_, i) => ({
      ...group(`p${i}`, 10 - (i % 5)),
      maxSeq: 100 - i,
    }));
    setup({ initialConnection: "conn-a" }, (o) => (o === 0 ? page : []), false, () => [
      ev("loaded", 90),
    ]);
    await screen.findByText("Title p0");
    await userEvent.click(screen.getByRole("button", { name: "[load more]" }));
    await act(async () => {
      await emit(EVENT_UNVIEWED_CHANGED, 0);
    });
    await new Promise((r) => setTimeout(r, 450));
    expect(screen.queryByRole("button", { name: /new$/ })).toBeNull();
  });

  it("closes the detail panel on Escape", async () => {
    setup();
    await userEvent.click(await screen.findByRole("button", { name: /Title 1/ }));
    await userEvent.click(await screen.findByText("Title 1a"));
    const mount = screen.getByTestId("event-detail-mount");
    expect(within(mount).getAllByText("Title 1a").length).toBeGreaterThan(0);
    within(mount).getByRole("button", { name: "Close detail" }).focus();
    await userEvent.keyboard("{Escape}");
    expect(within(mount).queryByText("Title 1a")).toBeNull();
  });

  it("drops groups already shown when paging", async () => {
    const page = Array.from({ length: 50 }, (_, i) => group(`p${i}`, 100 - i));
    setup({}, (o) => (o === 0 ? page : [group("p49", 51), group("last", 1)]));
    await userEvent.click(await screen.findByRole("button", { name: "[load more]" }));
    expect(await screen.findByText("Title last")).toBeTruthy();
    expect(screen.getAllByText("Title p49").length).toBe(1);
  });

  it("shows empty and error states", async () => {
    setup({}, () => []);
    expect(await screen.findByText("no events match")).toBeTruthy();
    cleanup();
    clearMocks();
    setup({}, () => [], true);
    expect((await screen.findByRole("alert")).textContent).toContain("boom");
  });
});
