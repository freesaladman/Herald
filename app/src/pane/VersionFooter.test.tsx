import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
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
