import { afterEach, describe, expect, it } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { VersionFooter } from "./VersionFooter";

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("VersionFooter", () => {
  it("shows the app version", async () => {
    mockIPC((cmd) => (cmd === "plugin:app|version" ? "1.2.3" : null));
    render(<VersionFooter />);
    expect(await screen.findByTestId("version-footer")).toHaveTextContent(
      "herald v1.2.3",
    );
  });

  it("renders nothing when the version is unavailable", async () => {
    mockIPC(() => {
      throw new Error("nope");
    });
    render(<VersionFooter />);
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("version-footer")).toBeNull();
  });
});

describe("VersionFooter updates", () => {
  const state = (over = {}) => ({
    version: null,
    installing: false,
    checking: false,
    failed: false,
    ...over,
  });

  it("offers the update and a refresh that checks", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      if (cmd === "plugin:app|version") return "1.2.3";
      if (cmd === "get_update_state") return state({ version: "1.3.0" });
      return null;
    });
    render(<VersionFooter />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Update to v1.3.0" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Check for updates" }));
    await waitFor(() => {
      expect(calls).toContain("install_update");
      expect(calls).toContain("check_for_updates");
    });
  });

  it("hides the update button when none is pending", async () => {
    mockIPC((cmd) => {
      if (cmd === "plugin:app|version") return "1.2.3";
      if (cmd === "get_update_state") return state();
      return null;
    });
    render(<VersionFooter />);
    await screen.findByTestId("version-footer");
    expect(screen.queryByRole("button", { name: /^Update to/ })).toBeNull();
  });
});
