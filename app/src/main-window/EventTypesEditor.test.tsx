import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { EventSettingValue, EventTypeRow } from "../api";
import { EventTypesEditor } from "./EventTypesEditor";

const row = (over: Partial<EventTypeRow>): EventTypeRow => ({
  type: "pr.opened",
  category: "pull requests",
  sources: ["pulls"],
  setting: null,
  defaultLevel: "pane",
  ruleCount: 0,
  stored: 0,
  ...over,
});

const rows: EventTypeRow[] = [
  row({ type: "pr.opened", stored: 4 }),
  row({ type: "pr.closed", defaultLevel: "ignore" }),
  row({ type: "branch.pushed", category: "branches", defaultLevel: "alert" }),
];

function setup(
  value: Record<string, EventSettingValue> = {},
  list: EventTypeRow[] = rows,
) {
  const onChange = vi.fn();
  render(<EventTypesEditor rows={list} value={value} onChange={onChange} />);
  return onChange;
}

afterEach(cleanup);

describe("EventTypesEditor", () => {
  it("renders a section per category with a labelled control per row", () => {
    setup();
    expect(screen.getByRole("heading", { name: "pull requests" })).toBeTruthy();
    expect(screen.getByRole("heading", { name: "branches" })).toBeTruthy();
    const group = screen.getByRole("radiogroup", { name: "Level for pr.closed" });
    expect(within(group).getAllByRole("radio")).toHaveLength(5);
    expect(within(group).getByRole("radio", { name: "default (store only)" })).toBeTruthy();
    expect(
      within(screen.getByRole("radiogroup", { name: "Level for branch.pushed" })).getByRole(
        "radio",
        { name: "default (alert)" },
      ),
    ).toBeTruthy();
  });

  it("reports the new map when a level is chosen", async () => {
    const onChange = setup({ "pr.closed": "off" });
    const group = screen.getByRole("radiogroup", { name: "Level for pr.opened" });
    await userEvent.click(within(group).getByRole("radio", { name: "store only" }));
    expect(onChange).toHaveBeenCalledWith({ "pr.closed": "off", "pr.opened": "ignore" });
  });

  it("removes the key when default is chosen", async () => {
    const onChange = setup({ "pr.opened": "alert", "pr.closed": "off" });
    const group = screen.getByRole("radiogroup", { name: "Level for pr.opened" });
    expect(within(group).getByRole("radio", { name: "alert" }).getAttribute("aria-checked")).toBe(
      "true",
    );
    await userEvent.click(within(group).getByRole("radio", { name: /^default/ }));
    expect(onChange).toHaveBeenCalledWith({ "pr.closed": "off" });
  });

  it("applies the group actions to that category only", async () => {
    const onChange = setup({ "pr.opened": "alert", "branch.pushed": "pane" });
    await userEvent.click(screen.getByRole("button", { name: "all off in pull requests" }));
    expect(onChange).toHaveBeenLastCalledWith({
      "pr.opened": "off",
      "pr.closed": "off",
      "branch.pushed": "pane",
    });
    await userEvent.click(screen.getByRole("button", { name: "all default in pull requests" }));
    expect(onChange).toHaveBeenLastCalledWith({ "branch.pushed": "pane" });
  });

  it("shows stored counts only when some row has events", () => {
    setup();
    expect(screen.getAllByTitle("Stored events")).toHaveLength(3);
    cleanup();
    setup({}, rows.map((r) => ({ ...r, stored: 0 })));
    expect(screen.queryAllByTitle("Stored events")).toHaveLength(0);
  });

  it("hints that a set level overrides rules", () => {
    setup({}, [row({ type: "pr.opened", ruleCount: 2 }), row({ type: "pr.closed" })]);
    const hint = screen.getByText("2 rules");
    expect(hint.getAttribute("title")).toMatch(/overrides rules/);
    expect(screen.queryByText(/\b0 rules?\b/)).toBeNull();
  });
});
