export const DEFAULT_TEXT_SIZE = 13;
export const MIN_TEXT_SIZE = 8;
export const MAX_TEXT_SIZE = 32;
export type TextSizeAction = "increase" | "decrease" | "reset";

export function validTextSize(size: number): boolean {
  return Number.isInteger(size) && size >= MIN_TEXT_SIZE && size <= MAX_TEXT_SIZE;
}

export function adjustTextSize(size: number, action: TextSizeAction): number {
  switch (action) {
    case "increase": return Math.min(MAX_TEXT_SIZE, size + 1);
    case "decrease": return Math.max(MIN_TEXT_SIZE, size - 1);
    case "reset": return DEFAULT_TEXT_SIZE;
  }
}
