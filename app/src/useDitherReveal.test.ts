import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { useDitherReveal, type RevealDirection } from "./useDitherReveal";

let now: number;
let frames: Map<number, FrameRequestCallback>;
let nextId: number;

function tick(ms: number) {
  now += ms;
  const pending = [...frames.entries()];
  frames.clear();
  act(() => {
    for (const [, cb] of pending) cb(now);
  });
}

beforeEach(() => {
  now = 0;
  nextId = 1;
  frames = new Map();
  vi.spyOn(performance, "now").mockImplementation(() => now);
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    const id = nextId++;
    frames.set(id, cb);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("useDitherReveal", () => {
  it("jumps to the end state and calls onDone under reduced motion", () => {
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    const onDone = vi.fn();
    const { result } = renderHook(() => useDitherReveal("in", 460, onDone));
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(result.current).toEqual({ mask: {}, edge: null });
    expect(frames.size).toBe(0);
  });

  it("dissolves out and calls onDone once the duration has passed", () => {
    const onDone = vi.fn();
    const { result } = renderHook(() => useDitherReveal("out", 340, onDone));
    expect(onDone).not.toHaveBeenCalled();
    tick(170);
    expect(result.current.edge).not.toBeNull();
    expect(onDone).not.toHaveBeenCalled();
    tick(170);
    expect(onDone).toHaveBeenCalledTimes(1);
  });

  it("continues from the current level when the direction flips", () => {
    const onDone = vi.fn();
    const { result, rerender } = renderHook(
      ({ dir }: { dir: RevealDirection }) =>
        useDitherReveal(dir, 400, dir === "out" ? onDone : undefined),
      { initialProps: { dir: "in" as RevealDirection } },
    );
    tick(100);
    const midMask = result.current.mask;
    expect(result.current.edge).not.toBeNull();
    rerender({ dir: "out" });
    // Remaining distance is 0.25 of 400ms = 100ms: not done at 50ms, done at 100ms.
    tick(50);
    expect(onDone).not.toHaveBeenCalled();
    expect(result.current.mask).not.toEqual({});
    expect(result.current.mask).not.toEqual(midMask);
    tick(50);
    expect(onDone).toHaveBeenCalledTimes(1);
  });
});
