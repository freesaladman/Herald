import { afterEach, describe, expect, it } from "vitest";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import * as api from "./api";

interface Call {
  cmd: string;
  args: unknown;
}

function record(result: unknown = null): Call[] {
  const calls: Call[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    return result;
  });
  return calls;
}

afterEach(() => clearMocks());

describe("command wrappers", () => {
  it.each<[string, () => Promise<unknown>, string, unknown]>([
    ["listUnviewed", () => api.listUnviewed(), "list_unviewed", undefined],
    ["unviewedCount", () => api.unviewedCount(), "unviewed_count", undefined],
    ["markViewed", () => api.markViewed(["a"]), "mark_viewed", { ids: ["a"] }],
    ["markAllViewed", () => api.markAllViewed(), "mark_all_viewed", undefined],
    [
      "activateRecord",
      () => api.activateRecord("a"),
      "activate_record",
      { id: "a" },
    ],
    [
      "queryEvents",
      () => api.queryEvents({}, { occurredUtc: "2026-12-01T10:00:00Z", seq: 5 }, 50),
      "query_events",
      { query: {}, before: { occurredUtc: "2026-12-01T10:00:00Z", seq: 5 }, limit: 50 },
    ],
    [
      "listHookLastRuns",
      () => api.listHookLastRuns(),
      "list_hook_last_runs",
      undefined,
    ],
    [
      "previewHookMatches",
      () => api.previewHookMatches({ name: "h" } as api.HookConfig, 24, 20),
      "preview_hook_matches",
      { hook: { name: "h" }, sinceHours: 24, limit: 20 },
    ],
    [
      "lastHookMatch",
      () => api.lastHookMatch("h", 168),
      "last_hook_match",
      { name: "h", sinceHours: 168 },
    ],
    ["openConfigFile", () => api.openConfigFile(), "open_config_file", undefined],
    [
      "pickDirectory",
      () => api.pickDirectory("C:/x"),
      "plugin:dialog|open",
      { options: { directory: true, multiple: false, defaultPath: "C:/x" } },
    ],
    ["getUiState", () => api.getUiState(), "get_ui_state", undefined],
    ["setPinned", () => api.setPinned(true), "set_pinned", { pinned: true }],
    [
      "listConnections",
      () => api.listConnections(),
      "list_connections",
      undefined,
    ],
    [
      "setSecret",
      () => api.setSecret("c", "s"),
      "set_secret",
      { connectionId: "c", secret: "s" },
    ],
    [
      "clearSecret",
      () => api.clearSecret("c"),
      "clear_secret",
      { connectionId: "c" },
    ],
    [
      "testConnection",
      () => api.testConnection("c"),
      "test_connection",
      { connectionId: "c" },
    ],
    ["toastClicked", () => api.toastClicked(), "toast_clicked", undefined],
    [
      "toastHover",
      () => api.toastHover(true),
      "toast_hover",
      { hovering: true },
    ],
    [
      "toastResize",
      () => api.toastResize(80),
      "toast_resize",
      { heightLogical: 80 },
    ],
    ["hidePane", () => api.hidePane(), "hide_pane", undefined],
    [
      "getEventTypes",
      () => api.getEventTypes("p", "c"),
      "get_event_types",
      { provider: "p", connectionId: "c" },
    ],
    [
      "getEventTypes without a connection",
      () => api.getEventTypes("p"),
      "get_event_types",
      { provider: "p", connectionId: null },
    ],
    [
      "setConnectionEvents",
      () => api.setConnectionEvents("c", { "a.b": "off" }),
      "set_connection_events",
      { id: "c", events: { "a.b": "off" } },
    ],
    ["listEventTypes", () => api.listEventTypes(), "list_event_types", undefined],
  ])("%s invokes the right command and args", async (_n, run, cmd, args) => {
    const calls = record();
    await run();
    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe(cmd);
    expect(calls[0].args ?? undefined).toEqual(args ?? {});
  });

  it("returns the command result", async () => {
    record(3);
    expect(await api.unviewedCount()).toBe(3);
  });

  it("turns a string rejection into an ApiError", async () => {
    mockIPC(() => {
      throw "boom";
    });
    const err = await api.hidePane().catch((e: unknown) => e);
    expect(err).toBeInstanceOf(api.ApiError);
    expect((err as api.ApiError).message).toBe("boom");
  });
});

describe("listeners", () => {
  it("onEventsAppended and onMainNavigate pass the payload through", async () => {
    mockIPC(() => null, { shouldMockEvents: true });
    const seqs: number[] = [];
    const navs: api.MainNav[] = [];
    const un1 = await api.onEventsAppended((n) => seqs.push(n));
    const un2 = await api.onMainNavigate((n) => navs.push(n));
    await emit(api.EVENT_EVENTS_APPENDED, 42);
    await emit(api.EVENT_MAIN_NAVIGATE, { section: "hooks" });
    expect(seqs).toEqual([42]);
    expect(navs).toEqual([{ section: "hooks" }]);
    un1();
    un2();
  });
});
