import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Event, HookConfig, HookMatchPreview } from "../api";
import { HookEditor, NEW_HOOK, hookToToml } from "./HookEditor";

const existing: HookConfig = {
  ...NEW_HOOK,
  name: "notify",
  on: ["pr.*"],
  run: { default: ["echo", "hi"] },
};

function setup(
  original: HookConfig | null,
  opts: {
    saveError?: string;
    preview?: (hook: HookConfig) => HookMatchPreview | Promise<HookMatchPreview>;
    seen?: Array<{ value: string; count: number }>;
    types?: string[];
    picked?: string | null;
  } = {},
) {
  const calls: Array<{ cmd: string; args: unknown }> = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    if (cmd === "preview_hook_matches") {
      const hook = (args as { hook: HookConfig }).hook;
      return opts.preview ? opts.preview(hook) : { matches: [], scanned: 0, truncated: false };
    }
    if (cmd === "distinct_values") return opts.seen ?? [];
    if (cmd === "plugin:dialog|open") return opts.picked ?? null;
    if (cmd === "list_event_types") return opts.types ?? [];
    if (cmd === "get_hook_toml") return '[[hooks]]\nname = "notify"\n';
    if ((cmd === "save_hook" || cmd === "save_hook_toml") && opts.saveError)
      throw opts.saveError;
    return null;
  });
  const onSaved = vi.fn();
  const onClose = vi.fn();
  render(<HookEditor original={original} onSaved={onSaved} onClose={onClose} />);
  return { calls, onSaved, onClose };
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("HookEditor", () => {
  it("browse sets the working directory and starts the picker at the current one", async () => {
    const user = userEvent.setup();
    const { calls } = setup({ ...existing, cwd: "C:/old" }, { picked: "C:/picked" });
    await user.click(screen.getByText("more"));
    await user.click(screen.getByRole("button", { name: "Browse for working directory" }));
    await waitFor(() => expect(screen.getByLabelText("Working directory")).toHaveValue("C:/picked"));
    const open = calls.find((c) => c.cmd === "plugin:dialog|open");
    expect(open?.args).toMatchObject({
      options: { directory: true, multiple: false, defaultPath: "C:/old" },
    });
  });

  it("cancelling the picker keeps the working directory", async () => {
    const user = userEvent.setup();
    const { calls } = setup({ ...existing, cwd: "C:/old" }, { picked: null });
    await user.click(screen.getByText("more"));
    await user.click(screen.getByRole("button", { name: "Browse for working directory" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "plugin:dialog|open")).toBe(true));
    expect(screen.getByLabelText("Working directory")).toHaveValue("C:/old");
  });

  it("saves a new hook with Rust defaults in snake_case and a null originalName", async () => {
    const user = userEvent.setup();
    const { calls, onSaved } = setup(null);
    await user.type(screen.getByLabelText("Name"), "build");
    await user.type(screen.getByLabelText("Add event type"), "pr.*{Enter}");
    await user.click(screen.getByRole("button", { name: "Add Argument default" }));
    await user.type(screen.getByLabelText("Argument default 1"), "make");
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(calls.find((c) => c.cmd === "save_hook")?.args).toEqual({
      hook: {
        ...NEW_HOOK,
        name: "build",
        on: ["pr.*"],
        run: { default: ["make"] },
      },
      originalName: null,
    });
  });

  it("sends the original name on rename and collapses single match values", async () => {
    const user = userEvent.setup();
    const { calls } = setup(existing);
    const name = screen.getByLabelText("Name");
    await user.clear(name);
    await user.type(name, "notify2");
    await user.click(screen.getByRole("button", { name: "Add match" }));
    await user.type(screen.getByLabelText("Match key 1"), "actor.kind");
    await user.type(screen.getByLabelText("Match value 1 1"), "human");
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const args = calls.find((c) => c.cmd === "save_hook")?.args as {
      hook: HookConfig;
      originalName: string;
    };
    expect(args.originalName).toBe("notify");
    expect(args.hook.name).toBe("notify2");
    expect(args.hook.match).toEqual({ "actor.kind": "human" });
  });

  it("open-url hides the command and sends no run", async () => {
    const user = userEvent.setup();
    const { calls } = setup(existing);
    await user.selectOptions(screen.getByLabelText("Action"), "open-url");
    expect(screen.queryByRole("group", { name: "Argument default" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook.action).toBe("open-url");
    expect(hook.run).toBeNull();
  });

  it("loads TOML for an existing hook and saves it with the original name", async () => {
    const user = userEvent.setup();
    const { calls, onSaved } = setup(existing);
    await user.click(screen.getByRole("radio", { name: "toml" }));
    const box = (await screen.findByLabelText("Hook TOML")) as HTMLTextAreaElement;
    await waitFor(() => expect(box.value).toContain('name = "notify"'));
    expect(calls.find((c) => c.cmd === "get_hook_toml")?.args).toEqual({ name: "notify" });
    await user.type(box, "# x");
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(calls.find((c) => c.cmd === "save_hook_toml")?.args).toEqual({
      text: '[[hooks]]\nname = "notify"\n# x',
      originalName: "notify",
    });
  });

  it("starts a new hook's TOML from the form values", async () => {
    const user = userEvent.setup();
    setup(null);
    await user.type(screen.getByLabelText("Name"), "build");
    await user.click(screen.getByRole("radio", { name: "toml" }));
    const box = (await screen.findByLabelText("Hook TOML")) as HTMLTextAreaElement;
    expect(box.value).toBe(hookToToml({ ...NEW_HOOK, name: "build" }));
    expect(box.value).toBe('[[hooks]]\nname = "build"\non = []\n');
  });

  it("marks the active view and ignores a click on it", async () => {
    const user = userEvent.setup();
    setup(existing);
    const radio = (n: string) => screen.getByRole("radio", { name: n });
    expect(radio("form").getAttribute("aria-checked")).toBe("true");
    await user.click(radio("form"));
    expect(screen.queryByLabelText("Hook TOML")).toBeNull();
    await user.click(radio("toml"));
    await screen.findByLabelText("Hook TOML");
    expect(radio("toml").getAttribute("aria-checked")).toBe("true");
    expect(radio("form").getAttribute("aria-checked")).toBe("false");
  });

  it("warns before discarding TOML edits when going back to the form", async () => {
    const user = userEvent.setup();
    setup(existing);
    await user.click(screen.getByRole("radio", { name: "toml" }));
    await user.type(await screen.findByLabelText("Hook TOML"), "x");
    await user.click(screen.getByRole("radio", { name: "form" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Hook TOML")).toBeTruthy();
    await user.click(screen.getByRole("radio", { name: "form" }));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
    expect(screen.getByLabelText("Name")).toBeTruthy();
  });

  it("shows save errors inline and keeps the input", async () => {
    const user = userEvent.setup();
    const { onSaved } = setup(null, { saveError: "hooks[0].on: empty\nhooks[0].name: required" });
    await user.type(screen.getByLabelText("Name"), "build");
    await user.type(screen.getByLabelText("Add event type"), "pr.*{Enter}");
    await user.selectOptions(screen.getByLabelText("Action"), "open-url");
    await user.click(screen.getByRole("button", { name: "save hook" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("hooks[0].on: empty");
    expect(alert.textContent).toContain("hooks[0].name: required");
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("build");
    expect(onSaved).not.toHaveBeenCalled();
  });

  it("Cancel closes when clean; Escape with edits asks first", async () => {
    const user = userEvent.setup();
    const { onClose } = setup(existing);
    await user.type(screen.getByLabelText("Name"), "x");
    await user.keyboard("{Escape}");
    const dialog = await screen.findByRole("dialog");
    expect(onClose).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "Discard" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("Cancel on an untouched form closes without asking", async () => {
    const user = userEvent.setup();
    const { onClose } = setup(existing);
    await user.click(screen.getByRole("button", { name: "cancel" }));
    expect(onClose).toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps interior empty args and empty match lists when saved unchanged", async () => {
    const user = userEvent.setup();
    const hook: HookConfig = {
      ...existing,
      run: { default: ["sh", "-c", "echo $1", "", "{pr.title}"] },
      match: { x: [] },
    };
    const { calls } = setup(hook);
    await user.click(screen.getByRole("button", { name: "Add Argument default" }));
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const saved = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(saved.run).toEqual(hook.run);
    expect(saved.match).toEqual({ x: [] });
  });

  it("keeps configured match values exactly but trims and drops blank added ones", async () => {
    const user = userEvent.setup();
    const hook: HookConfig = {
      ...existing,
      match: { "run.result": "", title: ["a b ", "c"] },
    };
    const { calls } = setup(hook);
    const adds = screen.getAllByRole("button", { name: /^Add Match value/ });
    await user.click(adds[1]);
    await user.type(screen.getByLabelText("Match value 2 3"), "  d  ");
    await user.click(adds[1]);
    await user.click(adds[0]);
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const saved = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(saved.match).toEqual({ "run.result": "", title: ["a b ", "c", "d"] });
  });

  it("blocks save on a bad or over-long timeout with an inline error", async () => {
    const user = userEvent.setup();
    const { calls } = setup(existing);
    const box = screen.getByLabelText("Timeout (seconds)");
    await user.clear(box);
    await user.type(box, "-1");
    expect(screen.getByRole("alert").textContent).toContain("whole number");
    await user.clear(box);
    await user.type(box, "1234567890");
    expect(screen.getByRole("alert").textContent).toContain("whole number");
    expect(screen.getByRole("button", { name: "save hook" })).toHaveProperty("disabled", true);
    expect(calls.some((c) => c.cmd === "save_hook")).toBe(false);
  });

  it("resets the form when the form-to-TOML discard is accepted", async () => {
    const user = userEvent.setup();
    setup(existing);
    await user.type(screen.getByLabelText("Name"), "zzz");
    await user.click(screen.getByRole("radio", { name: "toml" }));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
    await screen.findByLabelText("Hook TOML");
    await user.click(screen.getByRole("radio", { name: "form" }));
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("notify");
  });

  it("disables save until name, an on entry and a command or open-link exist", async () => {
    const user = userEvent.setup();
    setup(null);
    const save = () => screen.getByRole("button", { name: "save hook" });
    expect(save()).toHaveProperty("disabled", true);
    await user.type(screen.getByLabelText("Name"), "build");
    expect(save()).toHaveProperty("disabled", true);
    await user.type(screen.getByLabelText("Add event type"), "pr.*{Enter}");
    expect(save()).toHaveProperty("disabled", true);
    await user.click(screen.getByRole("button", { name: "Add Argument default" }));
    await user.type(screen.getByLabelText("Argument default 1"), "  ");
    expect(save()).toHaveProperty("disabled", true);
    await user.type(screen.getByLabelText("Argument default 1"), "make");
    expect(save()).toHaveProperty("disabled", false);
    await user.clear(screen.getByLabelText("Argument default 1"));
    expect(save()).toHaveProperty("disabled", true);
    await user.selectOptions(screen.getByLabelText("Action"), "open-url");
    expect(save()).toHaveProperty("disabled", false);
    await user.click(screen.getByRole("button", { name: "Remove pr.*" }));
    expect(save()).toHaveProperty("disabled", true);
    await user.clear(screen.getByLabelText("Name"));
    await user.type(screen.getByLabelText("Add event type"), "run.*{Enter}");
    expect(save()).toHaveProperty("disabled", true);
  });

  it("adds and removes WHEN chips, ignoring blanks and duplicates", async () => {
    const user = userEvent.setup();
    const { calls } = setup(existing);
    const box = screen.getByLabelText("Add event type");
    await user.type(box, "run.failed{Enter}");
    await user.type(box, "  {Enter}");
    await user.type(box, "pr.*{Enter}");
    await user.click(screen.getByRole("button", { name: "Remove pr.*" }));
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook.on).toEqual(["run.failed"]);
  });

  it("toggles the more disclosure and saves its fields", async () => {
    const user = userEvent.setup();
    const { calls } = setup(existing);
    const more = screen.getByText("more").closest("details") as HTMLDetailsElement;
    expect(more.open).toBe(false);
    await user.click(screen.getByText("more"));
    expect(more.open).toBe(true);
    await user.type(screen.getByLabelText("Working directory"), "C:/repo-alpha");
    await user.click(screen.getByLabelText("Detached"));
    const t = screen.getByLabelText("Timeout (seconds)");
    await user.clear(t);
    await user.type(t, "5");
    await user.click(screen.getByLabelText("Enabled"));
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook).toMatchObject({ cwd: "C:/repo-alpha", detached: true, timeout_secs: 5, enabled: false });
    await user.click(screen.getByText("more"));
    expect(more.open).toBe(false);
  });

  it("commits uncommitted add-box text on save, splitting commas, and counts it as dirty", async () => {
    const user = userEvent.setup();
    const { calls, onClose } = setup(existing);
    await user.type(screen.getByLabelText("Add event type"), "run.failed, pr.*, ,issue.*");
    await user.keyboard("{Escape}");
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Keep editing" }));
    expect(onClose).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook.on).toEqual(["pr.*", "run.failed", "issue.*"]);
  });

  it("keeps commas inside braces when splitting globs", async () => {
    const user = userEvent.setup();
    const { calls } = setup(null);
    await user.type(screen.getByLabelText("Name"), "b");
    await user.selectOptions(screen.getByLabelText("Action"), "open-url");
    await user.type(screen.getByLabelText("Add event type"), "pr.{{opened,closed}, run.*");
    await user.click(screen.getByRole("button", { name: "save hook" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook.on).toEqual(["pr.{opened,closed}", "run.*"]);
  });

  it("shows existing per-OS commands, locks the toggle and saves them unchanged", async () => {
    const user = userEvent.setup();
    const hook: HookConfig = { ...existing, run: { windows: ["cmd", "/c", "x"] } };
    const { calls } = setup(hook);
    const toggle = screen.getByLabelText("Per-OS overrides") as HTMLInputElement;
    expect(toggle.checked).toBe(true);
    expect(toggle.disabled).toBe(true);
    expect((screen.getByLabelText("Argument windows 1") as HTMLInputElement).value).toBe("cmd");
    const save = screen.getByRole("button", { name: "save hook" });
    expect(save).toHaveProperty("disabled", false);
    await user.click(save);
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    expect((calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook.run).toEqual(hook.run);
  });

  it("explains what is missing while save is disabled", async () => {
    const user = userEvent.setup();
    setup(null);
    const save = screen.getByRole("button", { name: "save hook" });
    expect(screen.getByText("needs: name, event type, command")).toBeTruthy();
    expect(save.getAttribute("aria-describedby")).toBeTruthy();
    await user.type(screen.getByLabelText("Name"), "b");
    expect(screen.getByText("needs: event type, command")).toBeTruthy();
  });

  it("escapes DEL and lone surrogates in TOML strings", () => {
    const t = hookToToml({ ...NEW_HOOK, name: "a\u007Fb\uD800c" });
    expect(t).toContain(String.raw`name = "a\u007Fb`+"\uFFFD"+`c"`);
  });

  describe("right column", () => {
    const ev = (id: string, title: string): Event =>
      ({ id, title, type: "pr.opened", occurredUtc: "2026-12-15T10:00:00Z" }) as Event;
    const previewCalls = (calls: Array<{ cmd: string; args: unknown }>) =>
      calls.filter((c) => c.cmd === "preview_hook_matches");

    it("debounces rapid edits into one preview call with the latest draft, uncommitted on-text included", async () => {
      const user = userEvent.setup();
      const { calls } = setup(null, {
        preview: () => ({ matches: [ev("1", "Alpha <b>opened</b>")], scanned: 5, truncated: false }),
      });
      await user.type(screen.getByLabelText("Add event type"), "pr.*");
      await screen.findByText(/Alpha <b>opened<\/b>/);
      expect(previewCalls(calls)).toHaveLength(1);
      expect((previewCalls(calls)[0].args as { hook: HookConfig; sinceHours: number; limit: number })).toMatchObject({
        hook: { on: ["pr.*"] },
        sinceHours: 24,
        limit: 20,
      });
      expect(screen.getByText("1 event")).toBeInTheDocument();
    });

    it("does not call preview without on entries and shows a hint", async () => {
      const user = userEvent.setup();
      const { calls } = setup(null);
      await user.type(screen.getByLabelText("Name"), "x");
      await new Promise((r) => setTimeout(r, 600));
      expect(previewCalls(calls)).toHaveLength(0);
      expect(screen.getByText("Add an event type to preview matches.")).toBeInTheDocument();
    });

    it("drops a stale response that resolves after a newer one", async () => {
      const user = userEvent.setup();
      const pending: Array<(p: HookMatchPreview) => void> = [];
      const { calls } = setup(existing, {
        preview: () => new Promise<HookMatchPreview>((res) => pending.push(res)),
      });
      await waitFor(() => expect(pending).toHaveLength(1));
      await user.type(screen.getByLabelText("Add event type"), "run.*{Enter}");
      await waitFor(() => expect(pending).toHaveLength(2));
      pending[1]({ matches: [ev("2", "Newer")], scanned: 1, truncated: false });
      await screen.findByText(/Newer/);
      pending[0]({ matches: [ev("1", "Older")], scanned: 1, truncated: false });
      await new Promise((r) => setTimeout(r, 50));
      expect(screen.queryByText(/Older/)).toBeNull();
      expect(previewCalls(calls)).toHaveLength(2);
    });

    it("shows the truncated note, the empty state and errors", async () => {
      setup(existing, {
        preview: () => ({ matches: [ev("1", "A")], scanned: 500, truncated: true }),
      });
      expect(await screen.findByText("+ more (scanned 500)")).toBeInTheDocument();
      expect(screen.getByText("1+ events")).toBeInTheDocument();
      cleanup();
      setup(existing);
      expect(await screen.findByText("nothing in the last 24h")).toBeInTheDocument();
      cleanup();
      setup(existing, {
        preview: () => {
          throw "scan failed";
        },
      });
      expect(await screen.findByText("scan failed")).toBeInTheDocument();
    });

    it("clears the old list while the new draft is pending and survives a null reply", async () => {
      const user = userEvent.setup();
      let n = 0;
      setup(existing, {
        preview: () => {
          n++;
          return (n === 1 ? { matches: [ev("1", "First")], scanned: 1, truncated: false } : null) as never;
        },
      });
      await screen.findByText(/First/);
      expect(screen.getByText("1 event")).toBeInTheDocument();
      await user.type(screen.getByLabelText("Add event type"), "x");
      expect(screen.queryByText(/First/)).toBeNull();
      expect(await screen.findByText("Unexpected preview response.")).toBeInTheDocument();
    });

    it("previews the TOML the form would write and updates with it", async () => {
      const user = userEvent.setup();
      setup(existing);
      const pre = screen.getByLabelText("Writes to config.toml").querySelector("pre");
      expect(pre?.textContent).toBe(hookToToml(existing));
      await user.type(screen.getByLabelText("Name"), "2");
      expect(pre?.textContent).toContain(`name = "notify2"`);
    });

    it("fetches common-type chips once, adds on click and hides present ones", async () => {
      const user = userEvent.setup();
      const { calls } = setup(existing, {
        seen: [
          { value: "pr.*", count: 9 },
          { value: "run.failed", count: 3 },
        ],
      });
      expect(await screen.findByRole("button", { name: "run.failed (3)" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "pr.* (9)" })).toBeNull();
      await user.click(screen.getByRole("button", { name: "run.failed (3)" }));
      expect(screen.queryByRole("button", { name: "run.failed (3)" })).toBeNull();
      expect(screen.getByRole("button", { name: "Remove run.failed" })).toBeInTheDocument();
      expect(calls.filter((c) => c.cmd === "distinct_values")).toHaveLength(1);
      expect(calls.find((c) => c.cmd === "distinct_values")?.args).toMatchObject({
        connection: null,
        path: "type",
        limit: 20,
      });
    });

    it("caps the common chips at the top 10", async () => {
      const seen = Array.from({ length: 15 }, (_, i) => ({ value: `t.${i}`, count: 20 - i }));
      setup(existing, { seen });
      await screen.findByRole("button", { name: "t.0 (20)" });
      const group = screen.getByRole("group", { name: "Common event types" });
      expect(within(group).getAllByRole("button", { name: /\(\d+\)$/ })).toHaveLength(10);
      expect(within(group).queryByRole("button", { name: "t.10 (10)" })).toBeNull();
    });

    it("lists all types lazily, filters, adds a chip and disables chosen ones", async () => {
      const user = userEvent.setup();
      const { calls } = setup(existing, { types: ["pr.*", "pr.created", "run.failed"] });
      expect(calls.some((c) => c.cmd === "list_event_types")).toBe(false);
      await user.click(screen.getByRole("button", { name: "all types" }));
      const item = await screen.findByRole("button", { name: "run.failed" });
      expect(screen.getByRole("button", { name: "pr.*" })).toBeDisabled();
      await user.type(screen.getByLabelText("Filter event types"), "run");
      expect(screen.queryByRole("button", { name: "pr.created" })).toBeNull();
      await user.click(item);
      expect(screen.getByRole("button", { name: "Remove run.failed" })).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "run.failed" })).toBeDisabled();
      expect(screen.getByLabelText("Filter event types")).toHaveFocus();
      await user.keyboard("{Escape}");
      expect(screen.queryByLabelText("Filter event types")).toBeNull();
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(screen.getByLabelText("Name")).toBeInTheDocument();
      expect(calls.filter((c) => c.cmd === "list_event_types")).toHaveLength(1);
    });

    it("Escape in the picker closes only the picker on a clean editor", async () => {
      const user = userEvent.setup();
      const { onClose } = setup(existing, { types: ["run.failed"] });
      await user.click(screen.getByRole("button", { name: "all types" }));
      await screen.findByRole("button", { name: "run.failed" });
      await user.keyboard("{Escape}");
      expect(screen.queryByLabelText("Filter event types")).toBeNull();
      expect(onClose).not.toHaveBeenCalled();
      expect(screen.queryByRole("dialog")).toBeNull();
    });
  });

  describe("environment variables", () => {
    const withEnv: HookConfig = { ...existing, env: { TOKEN: "s3cret" } };
    const lastSaved = (calls: Array<{ cmd: string; args: unknown }>) =>
      (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;

    it("shows a new value while typing, then masks and locks it after blur", async () => {
      const user = userEvent.setup();
      const { calls } = setup(existing);
      await user.click(screen.getByText("more"));
      await user.click(screen.getByRole("button", { name: "Add env" }));
      await user.type(screen.getByLabelText("Env name 1"), "KEY");
      const value = screen.getByLabelText("Env value 1");
      await user.type(value, "abc");
      expect(value).toHaveValue("abc");
      expect(value).not.toHaveAttribute("readonly");
      await user.tab();
      const locked = screen.getByLabelText("Env value 1");
      expect(locked).toHaveValue("••••••••");
      expect(locked).toHaveAttribute("readonly");
      await user.click(screen.getByRole("button", { name: "save hook" }));
      await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
      expect(lastSaved(calls).env).toEqual({ KEY: "abc" });
    });

    it("starts loaded rows locked and masks the form preview only", async () => {
      setup(withEnv);
      expect(screen.getByLabelText("Env value 1")).toHaveValue("••••••••");
      const pre = screen.getByLabelText("Writes to config.toml").querySelector("pre");
      expect(pre?.textContent).toContain('"TOKEN" = "********"');
      expect(pre?.textContent).not.toContain("s3cret");
      expect(hookToToml(withEnv)).toContain('"TOKEN" = "s3cret"');
    });

    it("unlocks empty on edit, replaces on typing, and keeps the old value when left empty", async () => {
      const user = userEvent.setup();
      const { calls } = setup(withEnv);
      await user.click(screen.getByText("more"));
      await user.click(screen.getByRole("button", { name: "Edit value 1" }));
      expect(screen.getByLabelText("Env value 1")).toHaveValue("");
      await user.tab();
      expect(screen.getByLabelText("Env value 1")).toHaveValue("••••••••");
      await user.click(screen.getByRole("button", { name: "Edit value 1" }));
      await user.type(screen.getByLabelText("Env value 1"), "new{Enter}");
      expect(screen.getByLabelText("Env value 1")).toHaveAttribute("readonly");
      await user.click(screen.getByRole("button", { name: "save hook" }));
      await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
      expect(lastSaved(calls).env).toEqual({ TOKEN: "new" });
    });

    it("keeps the old value when the replacement is left empty at save", async () => {
      const user = userEvent.setup();
      const { calls } = setup(withEnv);
      await user.click(screen.getByText("more"));
      await user.click(screen.getByRole("button", { name: "Edit value 1" }));
      await user.click(screen.getByRole("button", { name: "save hook" }));
      await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
      expect(lastSaved(calls).env).toEqual({ TOKEN: "s3cret" });
    });
  });
});
