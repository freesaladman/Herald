import { useEffect, useRef } from "react";
import { prefersReducedMotion } from "./dither";

export type CanvasDraw = (
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  seconds: number,
) => void;

/**
 * Runs `draw` every animation frame on the returned canvas while `active`.
 * The backing store matches the CSS size so dither cells stay crisp. With
 * reduced motion, one still frame is drawn instead.
 */
export function useCanvasLoop(draw: CanvasDraw, active = true) {
  const ref = useRef<HTMLCanvasElement | null>(null);
  const drawRef = useRef(draw);

  useEffect(() => {
    drawRef.current = draw;
  });

  useEffect(() => {
    const canvas = ref.current;
    if (!canvas || !active) return;
    const width = canvas.clientWidth;
    const height = canvas.clientHeight;
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    if (prefersReducedMotion()) {
      drawRef.current(ctx, width, height, 0);
      return;
    }
    let raf = 0;
    const start = performance.now();
    const step = (now: number) => {
      drawRef.current(ctx, width, height, (now - start) / 1000);
      raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
    return () => cancelAnimationFrame(raf);
  }, [active]);

  return ref;
}
