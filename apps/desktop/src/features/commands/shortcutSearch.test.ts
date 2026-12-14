import { describe, expect, it } from "vitest";
import { searchShortcuts } from "./shortcutSearch";

const choices = [
  { id: "preset.tmux", title: "Use tmux prefix", detail: "Reset prefix and keep app shortcuts" },
  { id: "prefix.key", title: "Terminal prefix", detail: "Ctrl+A" },
  { id: "prefix.pane.focus_left", title: "Prefix · Focus left", detail: "H" },
  { id: "tab.select_1", title: "Select tab 1", detail: "Ctrl+Shift+1" },
  { id: "tab.select_2", title: "Select tab 2", detail: "⌘2" },
  { id: "tab.switch", title: "Switch tab", detail: "Ctrl+Shift+2" },
  { id: "tab.move_right", title: "Move tab right", detail: "⌘⇧2" },
  { id: "terminal.focus", title: "Focus terminal", detail: "⌘⌥F" },
  { id: "session.rename", title: "Rename session", detail: "Unbound" },
  { id: "view.show_command_palette", title: "Show command palette", detail: "⌘⇧P" },
] as const;

function matches(query: string) {
  return searchShortcuts(choices, query, "en").map((choice) => choice.id);
}

describe("shortcut search", () => {
  it("preserves the original choices for an empty query", () => {
    expect(searchShortcuts(choices, " \t ", "en")).toBe(choices);
  });

  it.each(["cmd 2", "Command+2", "⌘2", "⌘ ２"])("distinguishes the exact modifiers in %s", (query) => {
    expect(matches(query)).toEqual(["tab.select_2"]);
  });

  it.each(["ctrl+shift+1", "ctrl shift 1", "Shift + Control + 1", "⌃⇧1"])("matches %s across label styles", (query) => {
    expect(matches(query)).toEqual(["tab.select_1"]);
  });

  it("matches named directions and arrow symbols while keeping modifier combinations distinct", () => {
    const arrows = [
      { id: "latest", title: "Return to latest", detail: "⌘↓" },
      { id: "scroll", title: "Scroll output", detail: "⌘⇧↓" },
      { id: "page", title: "Next page", detail: "⌘PageDown" },
      { id: "focus", title: "Focus pane", detail: "Ctrl+←" },
      { id: "resize", title: "Resize pane", detail: "Alt+Right" },
    ];
    const find = (query: string) => searchShortcuts(arrows, query, "en").map(({ id }) => id);
    for (const query of ["cmd+ArrowDown", "command down", "⌘↓"]) expect(find(query)).toEqual(["latest"]);
    for (const query of ["ArrowDown", "down", "↓"]) expect(find(query)).toEqual(["latest", "scroll"]);
    expect(find("ctrl+left")).toEqual(["focus"]);
    expect(find("option+→")).toEqual(["resize"]);
    expect(find("ctrl+down")).toEqual([]);
    expect(find("PageDown")).toEqual(["page"]);
  });

  it("matches modifier aliases without taking a key from the action name", () => {
    expect(matches("command option f")).toEqual(["terminal.focus"]);
    expect(matches("alt+cmd+F")).toEqual(["terminal.focus"]);
    expect(matches("option")).toEqual(["terminal.focus"]);
    expect(matches("ctrl shift")).toEqual(["tab.select_1", "tab.switch"]);
    expect(matches("cmd 1")).toEqual([]);
    expect(matches("ctrl+2")).toEqual([]);
    expect(matches("command palette")).toEqual(["view.show_command_palette"]);
  });

  it("searches titles, IDs, prefix strokes, and descriptions", () => {
    expect(matches("tab 2")).toEqual(["tab.select_2"]);
    expect(matches(" TAB.SELECT_1 ")).toEqual(["tab.select_1"]);
    expect(matches("ctrl a")).toEqual(["prefix.key"]);
    expect(matches("h")[0]).toBe("prefix.pane.focus_left");
    expect(matches("keep shortcuts")).toEqual(["preset.tmux"]);
    expect(matches("unbound")).toEqual(["session.rename"]);
  });

  it("ranks exact localized titles first and keeps ties in the original order", () => {
    const localized = [
      { id: "tab.previous", title: "上一个标签页", detail: "未绑定", position: 1 },
      { id: "tab.next", title: "下一个标签页", detail: "未绑定", position: 2 },
      { id: "tab.switch", title: "标签页", detail: "⌘⇧O", position: 3 },
    ];
    expect(searchShortcuts(localized, "标签页", "zh-Hans").map((choice) => choice.position)).toEqual([3, 1, 2]);
    expect(searchShortcuts(localized, "未绑定", "zh-Hans")).toEqual(localized.slice(0, 2));
  });
});
