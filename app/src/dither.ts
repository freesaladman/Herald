// Ordered (Bayer 4x4) dithering used by the empty-state eye and toast reveals.

const BAYER4 = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
const TAU = Math.PI * 2;

/** Threshold for cell (x, y), in (0, 1). */
export function bayer(x: number, y: number): number {
  return (BAYER4[(y & 3) * 4 + (x & 3)] + 0.5) / 16;
}

export function cssVar(el: Element, name: string, fallback: string): string {
  return getComputedStyle(el).getPropertyValue(name).trim() || fallback;
}

export function prefersReducedMotion(): boolean {
  return (
    typeof matchMedia === "function" &&
    matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export interface EyeColors {
  accent: string;
  line: string;
}

const BLINK_EVERY_S = 5;
const BLINK_AT_S = 4.6;
const BLINK_FOR_S = 0.22;

/** 1 when open, dipping towards 0 during the blink. */
export function eyeOpenness(t: number): number {
  const c = t % BLINK_EVERY_S;
  if (c <= BLINK_AT_S || c >= BLINK_AT_S + BLINK_FOR_S) return 1;
  const p = (c - BLINK_AT_S) / BLINK_FOR_S;
  return Math.max(0.08, Math.abs(Math.cos(p * Math.PI)));
}

/**
 * Empty-state eye: outline, rippling iris, faint rings sent outward, blink every 5 s.
 * Geometry is in 4 px cells; the canvas is sized in CSS px (240x112 in the pane).
 */
export function drawEye(
  ctx: CanvasRenderingContext2D,
  width: number,
  height: number,
  t: number,
  colors: EyeColors,
): void {
  const cell = 4;
  const cols = Math.ceil(width / cell);
  const rows = Math.ceil(height / cell);
  const cx = cols / 2;
  const cy = rows / 2;
  const phase = t * 2.4;
  const a = cols * 0.29;
  const b = rows * 0.3 * eyeOpenness(t);
  const inLens = (px: number, py: number, aa: number, bb: number) => {
    const u = (px - cx) / aa;
    if (Math.abs(u) >= 1 || bb <= 0) return false;
    return Math.abs(py - cy) <= bb * (1 - u * u);
  };

  ctx.clearRect(0, 0, width, height);
  for (let y = 0; y < rows; y++) {
    for (let x = 0; x < cols; x++) {
      const px = x + 0.5;
      const py = y + 0.5;
      const d = Math.hypot(px - cx, py - cy);
      const outer = inLens(px, py, a, b);
      const inner = inLens(px, py, a - 1.3, b - 1);
      let fill: string | null = null;
      let alpha = 1;
      if (outer && !inner) {
        fill = colors.line;
      } else if (inner) {
        const ring = 0.5 + 0.5 * Math.cos(((d - 1.7) * TAU) / 3.4 - phase);
        if (d <= 1.7 || ring > bayer(x, y)) fill = colors.accent;
      } else {
        const fade = Math.max(0, 1 - (d - 10) / 22);
        const v = (0.5 + 0.5 * Math.cos((d * TAU) / 5 - phase)) * fade * 0.5;
        if (v > bayer(x, y)) {
          fill = colors.accent;
          alpha = 0.4;
        }
      }
      if (fill) {
        ctx.globalAlpha = alpha;
        ctx.fillStyle = fill;
        ctx.fillRect(x * cell, y * cell, cell, cell);
      }
    }
  }
  ctx.globalAlpha = 1;
}

function maskUrl(cell: number, keep: (threshold: number) => boolean): string {
  let rects = "";
  for (let y = 0; y < 4; y++) {
    for (let x = 0; x < 4; x++) {
      if (keep(bayer(x, y))) {
        rects += `<rect x='${x * cell}' y='${y * cell}' width='${cell}' height='${cell}'/>`;
      }
    }
  }
  const size = cell * 4;
  const svg = `<svg xmlns='http://www.w3.org/2000/svg' width='${size}' height='${size}'>${rects}</svg>`;
  return `url("data:image/svg+xml,${encodeURIComponent(svg)}")`;
}

/** Repeating mask showing the cells whose threshold is below `level` (0 hides all, 1 shows all). */
export function ditherMask(level: number, cell = 3): string {
  return maskUrl(cell, (b) => b < level);
}

/** Mask for the accent edge that rides just ahead of a reveal. */
export function ditherEdgeMask(level: number, band = 0.16, cell = 3): string {
  return maskUrl(cell, (b) => b >= level && b < level + band);
}
