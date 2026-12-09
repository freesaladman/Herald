import { describe, expect, it } from "vitest";
import { bayer, ditherEdgeMask, ditherMask, eyeOpenness } from "./dither";

const rects = (url: string) => (decodeURIComponent(url).match(/<rect/g) ?? []).length;

describe("dither", () => {
  it("bayer thresholds are 16 distinct values in (0, 1)", () => {
    const values = new Set<number>();
    for (let y = 0; y < 4; y++) for (let x = 0; x < 4; x++) values.add(bayer(x, y));
    expect(values.size).toBe(16);
    for (const v of values) {
      expect(v).toBeGreaterThan(0);
      expect(v).toBeLessThan(1);
    }
    expect(bayer(4, 4)).toBe(bayer(0, 0));
  });

  it("mask grows from empty to full", () => {
    expect(rects(ditherMask(0))).toBe(0);
    expect(rects(ditherMask(0.5))).toBe(8);
    expect(rects(ditherMask(1))).toBe(16);
  });

  it("edge mask covers the band just above the level", () => {
    expect(rects(ditherEdgeMask(0.5, 0.25))).toBe(4);
    expect(rects(ditherEdgeMask(1))).toBe(0);
  });

  it("eye is open except during the blink", () => {
    expect(eyeOpenness(0)).toBe(1);
    expect(eyeOpenness(4.71)).toBeLessThan(0.2);
    expect(eyeOpenness(5)).toBe(1);
  });
});
