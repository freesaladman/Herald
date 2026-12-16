import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { HookExplain } from "../api";
import { RunNowConfirm } from "./RunNowConfirm";

const preview: HookExplain = {
  hook: "notify",
  enabled: true,
  matched: true,
  reason: null,
  argv: ["echo", "hello"],
  openUrl: null,
  error: null,
};

afterEach(cleanup);

describe("RunNowConfirm", () => {
  it("names the hook and event and calls back", async () => {
    const user = userEvent.setup();
    const onConfirm = vi.fn();
    const onCancel = vi.fn();
    render(
      <RunNowConfirm
        preview={preview}
        event={{ title: "Add widget" }}
        busy={false}
        onConfirm={onConfirm}
        onCancel={onCancel}
      />,
    );
    expect(screen.getByText("Run notify on Add widget")).toBeTruthy();
    await user.click(screen.getByRole("button", { name: "Run" }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it("disables Run while busy", () => {
    render(
      <RunNowConfirm
        preview={preview}
        event={{ title: "Add widget" }}
        busy
        onConfirm={() => {}}
        onCancel={() => {}}
      />,
    );
    expect(screen.getByRole("button", { name: "Run" })).toHaveProperty("disabled", true);
  });
});
