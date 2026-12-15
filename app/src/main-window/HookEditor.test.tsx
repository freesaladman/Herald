import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { HookConfig } from "../api";
import { HookEditor, NEW_HOOK, hookToToml } from "./HookEditor";

const existing: HookConfig = {
  ...NEW_HOOK,
  name: "notify",
  on: ["pr.*"],
  run: { default: ["echo", "hi"] },
};

function setup(
  original: HookConfig | null,
  opts: { saveError?: string } = {},
) {
  const calls: Array<{ cmd: string; args: unknown }> = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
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
  it("saves a new hook with Rust defaults in snake_case and a null originalName", async () => {
    const user = userEvent.setup();
    const { calls, onSaved } = setup(null);
    await user.type(screen.getByLabelText("Name"), "build");
    await user.click(screen.getByRole("button", { name: "Add On glob" }));
    await user.type(screen.getByLabelText("On glob 1"), "pr.*");
    await user.click(screen.getByRole("button", { name: "Add Argument default" }));
    await user.type(screen.getByLabelText("Argument default 1"), "make");
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "save_hook")).toBe(true));
    const hook = (calls.find((c) => c.cmd === "save_hook")?.args as { hook: HookConfig }).hook;
    expect(hook.action).toBe("open-url");
    expect(hook.run).toBeNull();
  });

  it("loads TOML for an existing hook and saves it with the original name", async () => {
    const user = userEvent.setup();
    const { calls, onSaved } = setup(existing);
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    const box = (await screen.findByLabelText("Hook TOML")) as HTMLTextAreaElement;
    await waitFor(() => expect(box.value).toContain('name = "notify"'));
    expect(calls.find((c) => c.cmd === "get_hook_toml")?.args).toEqual({ name: "notify" });
    await user.type(box, "# x");
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    const box = (await screen.findByLabelText("Hook TOML")) as HTMLTextAreaElement;
    expect(box.value).toBe(hookToToml({ ...NEW_HOOK, name: "build" }));
    expect(box.value).toBe('[[hooks]]\nname = "build"\non = []\n');
  });

  it("warns before discarding TOML edits when going back to the form", async () => {
    const user = userEvent.setup();
    setup(existing);
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    await user.type(await screen.findByLabelText("Hook TOML"), "x");
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Keep editing" }));
    expect(screen.getByLabelText("Hook TOML")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
    expect(screen.getByLabelText("Name")).toBeTruthy();
  });

  it("shows save errors inline and keeps the input", async () => {
    const user = userEvent.setup();
    const { onSaved } = setup(null, { saveError: "hooks[0].on: empty\nhooks[0].name: required" });
    await user.type(screen.getByLabelText("Name"), "build");
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    await user.click(screen.getByRole("button", { name: "Cancel" }));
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
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    await user.click(screen.getByRole("button", { name: "Save" }));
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
    expect(screen.getByRole("button", { name: "Save" })).toHaveProperty("disabled", true);
    expect(calls.some((c) => c.cmd === "save_hook")).toBe(false);
  });

  it("resets the form when the form-to-TOML discard is accepted", async () => {
    const user = userEvent.setup();
    setup(existing);
    await user.type(screen.getByLabelText("Name"), "zzz");
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Discard" }));
    await screen.findByLabelText("Hook TOML");
    await user.click(screen.getByRole("button", { name: "View as TOML" }));
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("notify");
  });

  it("escapes DEL and lone surrogates in TOML strings", () => {
    const t = hookToToml({ ...NEW_HOOK, name: "a\u007Fb\uD800c" });
    expect(t).toContain(String.raw`name = "a\u007Fb`+"\uFFFD"+`c"`);
  });
});
