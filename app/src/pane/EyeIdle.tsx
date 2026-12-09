import { cssVar, drawEye } from "../dither";
import { useCanvasLoop } from "../useCanvasLoop";

/** Empty-state mark shown above "All caught up". Decorative only. */
export function EyeIdle() {
  const ref = useCanvasLoop((ctx, width, height, t) => {
    const el = ctx.canvas;
    drawEye(ctx, width, height, t, {
      accent: cssVar(el, "--accent", "#f5b041"),
      line: cssVar(el, "--text", "#d4d4d4"),
    });
  });
  return (
    <canvas
      ref={ref}
      className="dither"
      aria-hidden="true"
      data-testid="eye-idle"
      style={{ width: 240, height: 112 }}
    />
  );
}
