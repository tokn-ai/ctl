import { describe, expect, it, vi } from "vitest";
import { HistoryWindow } from "./HistoryWindow";

describe("per-viewer history demand", () => {
  const coverage = (loaded: number, generation = "1") => ({
    generation, total_rows: String(loaded), deferred_rows: String(10_000 - loaded), scrollback_limit: "10000",
  });

  it("coalesces scrolls and remembers full-history demand during a transfer", () => {
    const history = new HistoryWindow();
    const send = vi.fn().mockResolvedValue(undefined);
    history.bind(send);
    history.replace("current", coverage(64));
    history.installed("current", 64);
    expect(history.read(64, 54, 24)).toBe(false);
    expect(send).not.toHaveBeenCalled();
    history.read(64, 24, 24);
    history.read(64, 0, 24);
    history.read(64, 0, 24, true);
    expect(send).toHaveBeenCalledExactlyOnceWith(256);
    history.replace("current", coverage(64));
    history.installed("current", 64);
    expect(send).toHaveBeenCalledOnce();
    history.replace("current", coverage(256));
    expect(history.installed("stale", 64)).toBe(false);
    expect(send).toHaveBeenCalledOnce();
    expect(history.installed("current", 256)).toBe(true);
    expect(send.mock.calls).toEqual([[256], [10_000]]);
    history.replace("current", coverage(10_000));
    history.installed("current", 10_000);
    expect(history.read(10_000, 0, 24, true)).toBe(false);
  });

  it("carries a queued full search across transports without sending it twice", () => {
    const history = new HistoryWindow();
    const first = vi.fn().mockResolvedValue(undefined);
    const second = vi.fn().mockResolvedValue(undefined);
    const unbind = history.bind(first);
    history.replace("current", coverage(64));
    history.installed("current", 64);
    history.read(64, 0, 24);
    history.read(64, 0, 24, true);
    expect(first).toHaveBeenCalledExactlyOnceWith(256);
    unbind();
    expect(history.depth).toBe(10_000);
    expect(history.expanding).toBe(true);
    history.bind(second);
    history.replace("reconnected", coverage(10_000));
    history.installed("reconnected", 10_000);
    expect(history.expanding).toBe(false);
    expect(second).not.toHaveBeenCalled();
  });

  it("does not fetch a queued deep search after it was dismissed", () => {
    const history = new HistoryWindow();
    const send = vi.fn().mockResolvedValue(undefined);
    history.bind(send, true, vi.fn());
    history.replace("initial", coverage(64));
    history.installed("initial", 64);
    history.read(64, 0, 24);
    history.read(64, 0, 24, true, true);
    history.releaseFind();
    history.replace("partial", coverage(256));
    history.installed("partial", 256);
    expect(send).toHaveBeenCalledExactlyOnceWith(256);
    expect(history.depth).toBe(256);
  });

  it("releases the lease on a failed checkpoint request and can retry", async () => {
    const history = new HistoryWindow();
    const send = vi.fn().mockRejectedValueOnce(new Error("closed")).mockResolvedValue(undefined);
    const native = vi.fn().mockResolvedValue(null);
    history.bind(send, true, native);
    history.replace("initial", coverage(64));
    history.installed("initial", 64);
    history.read(64, 0, 24, true, true);
    await vi.waitFor(() => expect(history.finding).toBe(false));
    expect(native).toHaveBeenCalledWith(send.mock.calls[0][1], { kind: "release" });
    expect(history.depth).toBeUndefined();
    history.read(64, 0, 24, true, true);
    expect(send.mock.calls[1][1]).not.toBe(send.mock.calls[0][1]);
  });

  it("counts locally appended rows and retires demand on clear or detach", () => {
    const history = new HistoryWindow();
    const send = vi.fn().mockResolvedValue(undefined);
    const unbind = history.bind(send);
    history.replace("current", coverage(64));
    history.installed("current", 64);
    expect(history.read(10_000, 0, 24)).toBe(false);
    history.read(200, 20, 24);
    expect(send).toHaveBeenCalledExactlyOnceWith(800);
    history.replace("current", coverage(0, "2"));
    history.installed("current", 0);
    expect(history.depth).toBeUndefined();
    unbind();
    expect(history.read(0, 0, 24)).toBe(false);
    expect(send).toHaveBeenCalledOnce();
  });
});
