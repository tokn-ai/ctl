import { describe, expect, it } from "vitest";
import { gridTextFit } from "./gridTextFit";

describe("fitting an entire fixed grid", () => {
  const grid = { columns: 80, rows: 24 };
  const cell = { width: 7.8, height: 17 };

  it("scales both ways within the text size limits and scrolls if the minimum still clips", () => {
    const measured = new Map([[13, cell]]);
    const fit = (width: number, height: number) => gridTextFit(grid, width, height, 13, measured);
    expect(fit(2000, 1200)).toEqual({ size: 32, clipped: false });
    expect(fit(1200, 800)).toEqual({ size: 25, clipped: false });
    expect(fit(624, 408)).toEqual({ size: 13, clipped: false });
    expect(fit(512, 444)).toEqual({ size: 10, clipped: false });
    expect(fit(800, 320)).toEqual({ size: 10, clipped: false });
    expect(fit(324, 400)).toEqual({ size: 8, clipped: true });
    expect(fit(0, 0)).toBeUndefined();
  });

  it("rounds the whole painted grid and keeps a corrected enlargement stable", () => {
    const measured = new Map([[13, cell]]);
    const fit = (width: number) => gridTextFit(grid, width, 800, 13, measured);
    expect(fit(1200)?.size).toBe(25);
    measured.set(25, { width: 15.01, height: 33 });
    expect(fit(1200)?.size).toBe(24);
    measured.set(24, { width: 14.4, height: 32 });
    expect(fit(1200)).toEqual({ size: 24, clipped: false });
    expect(fit(1201)).toEqual({ size: 25, clipped: false });
  });

  it("uses painted row heights to correct the estimate without bouncing between sizes", () => {
    const measured = new Map([[13, cell]]);
    const fit = () => gridTextFit(grid, 800, 320, 13, measured);
    expect(fit()?.size).toBe(10);
    measured.set(10, { width: 6, height: 14 });
    expect(fit()?.size).toBe(9);
    measured.set(9, { width: 5.4, height: 13 });
    expect(fit()).toEqual({ size: 9, clipped: false });
    expect(gridTextFit(grid, 800, 336, 13, measured)?.size).toBe(10);
  });
});
