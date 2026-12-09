import { useEffect, useRef, useState, type CSSProperties } from "react";
import { ditherEdgeMask, ditherMask, prefersReducedMotion } from "./dither";

export type RevealDirection = "in" | "out";

export interface DitherReveal {
  /** Spread onto the element being revealed. Empty once fully shown. */
  mask: CSSProperties;
  /** Style for an absolutely positioned accent overlay, or null when nothing to draw. */
  edge: CSSProperties | null;
}

const CELL = 3;
const STEPS = 16;

function maskStyle(image: string): CSSProperties {
  const size = `${CELL * 4}px ${CELL * 4}px`;
  return {
    maskImage: image,
    WebkitMaskImage: image,
    maskSize: size,
    WebkitMaskSize: size,
    maskRepeat: "repeat",
    WebkitMaskRepeat: "repeat",
  };
}

/**
 * Dissolves an element in or out with a Bayer mask, so it works on the
 * transparent toast window (nothing is painted over the card). The level is
 * quantised to 16 steps, one per Bayer threshold, so React re-renders at most
 * 16 times per reveal. A direction flip continues from the current level, and
 * durationMs is the time for a full 0 to 1 sweep.
 */
export function useDitherReveal(
  direction: RevealDirection,
  durationMs: number,
  onDone?: () => void,
): DitherReveal {
  const [level, setLevel] = useState(direction === "in" ? 0 : 1);
  const levelRef = useRef(level);
  const doneRef = useRef(onDone);

  useEffect(() => {
    doneRef.current = onDone;
  });

  useEffect(() => {
    const target = direction === "in" ? 1 : 0;
    const finish = () => {
      levelRef.current = target;
      setLevel(target);
      doneRef.current?.();
    };
    const from = levelRef.current;
    const total = Math.abs(target - from) * durationMs;
    if (prefersReducedMotion() || total <= 0) {
      finish();
      return;
    }
    let raf = 0;
    const start = performance.now();
    const step = (now: number) => {
      const p = Math.min(1, (now - start) / total);
      if (p >= 1) {
        finish();
        return;
      }
      const next = Math.round((from + (target - from) * p) * STEPS) / STEPS;
      levelRef.current = next;
      setLevel(next);
      raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [direction, durationMs]);

  if (level >= 1) return { mask: {}, edge: null };
  return {
    mask: maskStyle(ditherMask(level, CELL)),
    edge: {
      position: "absolute",
      inset: 0,
      pointerEvents: "none",
      background: "var(--accent)",
      ...maskStyle(ditherEdgeMask(level, 0.16, CELL)),
    },
  };
}
