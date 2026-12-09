import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { EVENT_TOASTS, type ToastCard } from "../api";
import { Toast } from "./Toast";

function card(over: Partial<ToastCard>): ToastCard {
  return {
    cardId: "1",
    severity: "info",
    title: "Title",
    subtitle: null,
    count: 1,
    durationMs: 5000,
    test: false,
    ...over,
  };
}

let calls: { cmd: string; args: unknown }[];

beforeEach(() => {
  calls = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  mockIPC(
    (cmd, args) => {
      calls.push({ cmd, args });
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await Promise.resolve();
  clearMocks();
  vi.unstubAllGlobals();
});

async function show(cards: ToastCard[]) {
  render(<Toast />);
  await act(async () => {});
  await act(async () => {
    await emit(EVENT_TOASTS, cards);
  });
}

describe("Toast", () => {
  it("renders titles as literal text with count pill and TEST tag", async () => {
    await show([
      card({ title: "<b>bold</b>", subtitle: "repo", count: 3, test: true }),
    ]);
    expect(await screen.findByText("<b>bold</b>")).toBeInTheDocument();
    expect(screen.getByText("repo")).toBeInTheDocument();
    const count = screen.getByText("3");
    expect(count).toBeInTheDocument();
    expect(count.parentElement?.textContent).toContain("\u00d7");
    expect(screen.getByText("TEST")).toBeInTheDocument();
  });

  it("invokes toast_clicked when a card is clicked", async () => {
    await show([card({})]);
    await userEvent.click(await screen.findByTestId("toast-card"));
    expect(calls.some((c) => c.cmd === "toast_clicked")).toBe(true);
  });

  it("ignores clicks on a card that is leaving", async () => {
    await show([card({ title: "Gone" })]);
    const el = await screen.findByTestId("toast-card");
    await act(async () => {
      await emit(EVENT_TOASTS, []);
    });
    expect(el.style.pointerEvents).toBe("none");
    calls.length = 0;
    fireEvent.click(el);
    expect(calls.some((c) => c.cmd === "toast_clicked")).toBe(false);
  });

  it("invokes toast_hover on enter and leave", async () => {
    await show([card({})]);
    const el = await screen.findByTestId("toast-card");
    await userEvent.hover(el);
    await userEvent.unhover(el);
    const hovers = calls.filter((c) => c.cmd === "toast_hover");
    expect(hovers.map((c) => c.args)).toEqual([
      { hovering: true },
      { hovering: false },
    ]);
  });

  it("reports height 0 when there are no cards", async () => {
    await show([]);
    expect(calls).toContainEqual({
      cmd: "toast_resize",
      args: { heightLogical: 0 },
    });
  });

  it("keeps a removed card until its dissolve-out ends, then reports height 0", async () => {
    vi.useFakeTimers({
      toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance"],
    });
    try {
      await show([card({ title: "Gone" })]);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });
      expect(screen.getByText("Gone")).toBeInTheDocument();
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(
        56,
      );
      calls.length = 0;
      await act(async () => {
        await emit(EVENT_TOASTS, []);
      });
      expect(screen.getByText("Gone")).toBeInTheDocument();
      expect(calls).not.toContainEqual({
        cmd: "toast_resize",
        args: { heightLogical: 0 },
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(screen.queryByText("Gone")).not.toBeInTheDocument();
      expect(calls).toContainEqual({
        cmd: "toast_resize",
        args: { heightLogical: 0 },
      });
    } finally {
      vi.useRealTimers();
      vi.restoreAllMocks();
    }
  });

  it("keeps new order and leaves a removed card next to its old neighbour", async () => {
    vi.useFakeTimers({
      toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance"],
    });
    try {
      const ids = (list: string[]) =>
        list.map((id) => card({ cardId: id, title: id }));
      await show(ids(["a", "b", "c", "more"]));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });
      await act(async () => {
        await emit(EVENT_TOASTS, ids(["b", "c", "d", "more"]));
      });
      expect(
        screen.getAllByTestId("toast-card").map((el) => el.textContent),
      ).toEqual(["a", "b", "c", "d", "more"]);
    } finally {
      vi.useRealTimers();
      vi.restoreAllMocks();
    }
  });

  it("clears leaving when a removed id returns", async () => {
    vi.useFakeTimers({
      toFake: ["requestAnimationFrame", "cancelAnimationFrame", "performance"],
    });
    try {
      await show([card({ title: "X" })]);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(600);
      });
      vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(
        56,
      );
      await act(async () => {
        await emit(EVENT_TOASTS, []);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(100);
      });
      calls.length = 0;
      await act(async () => {
        await emit(EVENT_TOASTS, [card({ title: "X" })]);
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1000);
      });
      expect(screen.getByText("X")).toBeInTheDocument();
      expect(calls).not.toContainEqual({
        cmd: "toast_resize",
        args: { heightLogical: 0 },
      });
    } finally {
      vi.useRealTimers();
      vi.restoreAllMocks();
    }
  });
});
