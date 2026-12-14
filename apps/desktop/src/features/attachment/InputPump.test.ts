import { describe, expect, it, vi } from "vitest";
import { InputPump } from "./InputPump";

describe("InputPump", () => {
  it("preserves input order with one send in flight", async () => {
    const sent: number[] = [];
    let releaseFirst!: () => void;
    const firstPending = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    const pump = new InputPump(async (data) => {
      if (sent.length === 0) {
        sent.push(data[0]);
        await firstPending;
      } else {
        sent.push(data[0]);
      }
    }, () => undefined);

    expect(pump.push(new Uint8Array([1]))).toBe("accepted");
    expect(pump.push(new Uint8Array([2]))).toBe("accepted");
    await Promise.resolve();
    expect(sent).toEqual([1]);
    releaseFirst();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(sent).toEqual([1, 2]);
  });

  it("rejects input once its bounded queue is full", () => {
    const pump = new InputPump(
      () => new Promise(() => undefined),
      () => undefined,
      2,
    );

    expect(pump.push(new Uint8Array([1, 2]))).toBe("accepted");
    expect(pump.push(new Uint8Array([3]))).toBe("busy");
  });

  it("keeps one large event intact between keystrokes and frees its slot only after sending", async () => {
    let release!: () => void;
    const pending = new Promise<void>((resolve) => { release = resolve; });
    const sent: number[] = [];
    const pump = new InputPump(async (data) => {
      sent.push(data.length);
      if (data.length > 64 * 1024) await pending;
    }, vi.fn());
    const limit = 1024 * 1024;
    expect(pump.push(new Uint8Array(1))).toBe("accepted");
    expect(pump.push(new Uint8Array(limit))).toBe("accepted");
    expect(pump.push(new Uint8Array(limit + 1))).toBe("too_large");
    expect(pump.push(new Uint8Array(limit - 1))).toBe("busy");
    await Promise.resolve();
    expect(sent).toEqual([1, limit]);
    expect(pump.push(new Uint8Array(64 * 1024 + 1))).toBe("busy");
    expect(pump.push(new Uint8Array(64 * 1024))).toBe("accepted");
    expect(pump.push(new Uint8Array(1))).toBe("busy");
    release();
    await vi.waitFor(() => expect(sent).toEqual([1, limit, 64 * 1024]));
    expect(pump.push(new Uint8Array(limit - 1))).toBe("accepted");
    expect(sent).toEqual([1, limit, 64 * 1024, limit - 1]);
  });

  it("clears queued input without corrupting in-flight byte accounting", async () => {
    const sent: number[] = [];
    let releaseFirst!: () => void;
    const firstPending = new Promise<void>((resolve) => {
      releaseFirst = resolve;
    });
    const pump = new InputPump(async (data) => {
      sent.push(data[0]);
      if (sent.length === 1) {
        await firstPending;
      }
    }, () => undefined, 4);

    expect(pump.push(new Uint8Array([1, 1]))).toBe("accepted");
    expect(pump.push(new Uint8Array([2, 2]))).toBe("accepted");
    expect(pump.push(new Uint8Array(5))).toBe("accepted");
    await Promise.resolve();
    pump.clear();

    expect(pump.push(new Uint8Array([3, 3]))).toBe("accepted");
    expect(pump.push(new Uint8Array([4]))).toBe("busy");
    expect(pump.push(new Uint8Array(5).fill(5))).toBe("accepted");
    releaseFirst();
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(sent).toEqual([1, 3, 5]);
    expect(pump.push(new Uint8Array([4, 4, 4, 4]))).toBe("accepted");
  });
});
