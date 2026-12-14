import { describe, expect, it } from "vitest";
import { CONFIGURABLE_COMMAND_IDS, NUMBERED_TAB_COMMAND_IDS } from "./commandIds";
import command_ids from "./commandIds.contract.json";

describe("frontend and native command contract", () => {
  it("keeps the native validation fixture in sync with every configurable command", () => {
    // Rust validates this same fixture: rejecting the hyphen in ctl-taskd.restart
    // previously prevented the entire native shortcut menu from being installed.
    expect(CONFIGURABLE_COMMAND_IDS).toEqual(command_ids);
    expect(new Set(command_ids).size).toBe(command_ids.length);
  });

  it("registers tab positions 1 through 9 in strip order", () => {
    const positions = Array.from({ length: 9 }, (_, index) => `tab.select_${index + 1}`);
    expect(NUMBERED_TAB_COMMAND_IDS).toEqual(positions);
    expect(CONFIGURABLE_COMMAND_IDS.filter((id) => id.startsWith("tab.select_"))).toEqual(positions);
  });
});
