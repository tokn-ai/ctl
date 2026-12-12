// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { onVisibilityChange } from "./onVisibilityChange";

afterEach(() => { vi.restoreAllMocks(); });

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
