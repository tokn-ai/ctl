import type { ProposedDimensions } from "./TerminalPresenter";
import { MAX_TEXT_SIZE, MIN_TEXT_SIZE } from "./terminalTextSize";

export interface GridTextFit {
  size: number;
  clipped: boolean;
}

// Scale in either direction from the preferred font. Once xterm paints a size,
// its measured cells take precedence, including line-height rounding. Keeping
// those measurements avoids oscillating between two sizes at a boundary.
export function gridTextFit(
  grid: ProposedDimensions, width: number, height: number, preferred: number,
  measured: ReadonlyMap<number, { width: number; height: number }>,
): GridTextFit | undefined {
  const natural = measured.get(preferred);
  if (!natural || !width || !height) return;
  for (let size = MAX_TEXT_SIZE; size >= MIN_TEXT_SIZE; size--) {
    const cell = measured.get(size);
    const w = cell?.width ?? natural.width * size / preferred;
    const h = cell?.height ?? natural.height * size / preferred;
    if (Math.round(grid.columns * w) <= width && Math.round(grid.rows * h) <= height)
      return { size, clipped: false };
  }
  return { size: MIN_TEXT_SIZE, clipped: true };
}
