// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { onVisibilityChange, onWindowFocus } from "./windowActivity";

afterEach(() => { vi.restoreAllMocks(); });

it("batches focus with a simultaneous show and drops refreshes after cleanup", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  const refresh = vi.fn();
  const focus_only = vi.fn();
  const stop = onWindowFocus(refresh, { also_on_show: true });
  const stop_focus = onWindowFocus(focus_only);
  try {
    window.dispatchEvent(new Event("focus"));
    document.dispatchEvent(new Event("visibilitychange"));
    expect(refresh).not.toHaveBeenCalled();
    expect(focus_only).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(refresh).toHaveBeenCalledOnce();
    expect(focus_only).toHaveBeenCalledOnce();
    visibility.mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    await Promise.resolve();
    expect(refresh).toHaveBeenCalledOnce();
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    await Promise.resolve();
    expect(refresh).toHaveBeenCalledTimes(2);
    expect(focus_only).toHaveBeenCalledOnce();
    window.dispatchEvent(new Event("focus"));
  } finally {
    stop();
    stop_focus();
  }
  await Promise.resolve();
  expect(refresh).toHaveBeenCalledTimes(2);
  expect(focus_only).toHaveBeenCalledOnce();
});

it("delivers only the latest visibility after render and drops pending work on unsubscribe", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  const notify = vi.fn();
  const unsubscribe = onVisibilityChange(notify);
  try {
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    visibility.mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(notify).not.toHaveBeenCalled();
    await Promise.resolve();
    expect(notify.mock.calls).toEqual([[false]]);
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    await Promise.resolve();
    expect(notify.mock.calls).toEqual([[false], [true]]);
    document.dispatchEvent(new Event("visibilitychange"));
  } finally {
    unsubscribe();
  }
  await Promise.resolve();
  expect(notify).toHaveBeenCalledTimes(2);
});
