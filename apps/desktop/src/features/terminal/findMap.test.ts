import { describe, expect, it, vi } from "vitest";
import { findMap, nearestMatch } from "./findMap";

describe("terminal Find map", () => {
  it("skips dense clusters without visiting every result and keeps exact navigation", () => {
    const length = 1_000_000;
    const matches = {
      length,
      start: vi.fn((index: number) => index + 150),
      lowerBound: vi.fn((cell: number) => Math.max(0, Math.min(length, Math.ceil(cell - 150)))),
    };
    const map = findMap(matches, 876_543, 150, length);
    expect(map.marks.length).toBeLessThanOrEqual(180);
    expect(map.active).toBe(0.876543);
    expect(matches.start.mock.calls.length).toBeLessThanOrEqual(181);
    expect(matches.lowerBound.mock.calls.length).toBeLessThanOrEqual(181);
    expect(nearestMatch(matches, 150 + 543.8)).toBe(544);
    expect(nearestMatch(matches, 150 + 543.2)).toBe(543);
  });
});
