// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import { usePendingTabCloses } from "./usePendingTabCloses";

it("rejects overlapping closes synchronously and protects a new close after a restart", () => {
  const { result, unmount } = renderHook(usePendingTabCloses);
  const { reserveTabs, cancelTabCloses, isClosingTab } = result.current;
  let original!: NonNullable<ReturnType<typeof reserveTabs>>;
  let replacement!: NonNullable<ReturnType<typeof reserveTabs>>;
  act(() => {
    original = reserveTabs(["first", "second"])!;
    expect(reserveTabs(["second", "third"])).toBeNull();
    expect(isClosingTab("third")).toBe(false);
    cancelTabCloses((key) => key === "first");
    replacement = reserveTabs(["first"])!;
    expect(original.owns("first")).toBe(false);
    expect(original.owns("second")).toBe(true);
    original.release();
  });
  expect(result.current.closingTabKeys).toEqual(new Set(["first"]));
  act(() => replacement.release());
  expect(result.current.closingTabKeys.size).toBe(0);
  unmount();
});
