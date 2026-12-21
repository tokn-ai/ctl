import { describe, expect, it } from "vitest";
import { decodeMarkdownAnchor, detectFileLinks, parseFileLink } from "./fileLinks";

describe("terminal file links", () => {
  it.each([
    ["src/main.rs#L10", { path: "src/main.rs", line: 10, column: null }],
    ["src/main.rs:10", { path: "src/main.rs", line: 10, column: null }],
    ["main.rs#L12:3", { path: "main.rs", line: 12, column: 3 }],
    ["C:\\work\\main.ts#L9", { path: "C:\\work\\main.ts", line: 9, column: null }],
    ["./dir#tag/README.md#L2", { path: "./dir#tag/README.md", line: 2, column: null }],
    ["src/main.rs:12:3", { path: "src/main.rs", line: 12, column: 3 }],
    ["main.rs:12:3", { path: "main.rs", line: 12, column: 3 }],
    ["C:\\work\\main.ts:9", { path: "C:\\work\\main.ts", line: 9, column: null }],
    ["file://terminal-host/work/a%20b.md#L42", { path: "/work/a b.md", line: 42, column: null }],
    ["file:///work/a.md#42:5", { path: "/work/a.md", line: 42, column: 5 }],
    ["file:///work/a.md%23L42", { path: "/work/a.md#L42", line: null, column: null }],
    ["file:///C:/work/main.ts:2:4", { path: "C:/work/main.ts", line: 2, column: 4 }],
    ["../README.md", { path: "../README.md", line: null, column: null }],
    ["docs/engine.md#one-game-and-several-ui-clients", { path: "docs/engine.md", anchor: "one-game-and-several-ui-clients", line: null, column: null }],
    ["./dir#tag/README.MARKDOWN#getting-started-1", { path: "./dir#tag/README.MARKDOWN", anchor: "getting-started-1", line: null, column: null }],
    ["file://terminal-host/work/a%23b.md#%E6%B5%8B%E8%AF%95", { path: "/work/a#b.md", anchor: "测试", line: null, column: null }],
    ["guide.md#2026", { path: "guide.md", anchor: "2026", line: null, column: null }],
    ["guide.md#L2:3", { path: "guide.md", line: 2, column: 3 }],
    ["guide.md#draft/notes.txt", { path: "guide.md#draft/notes.txt", line: null, column: null }],
    ["file:///work/guide.md%23draft", { path: "/work/guide.md#draft", line: null, column: null }],
    ["notes.txt#draft", { path: "notes.txt#draft", line: null, column: null }],
  ])("parses %s", (value, expected) => expect(parseFileLink(value)).toEqual(expected));

  it.each([
    "javascript:alert(1)", "javascript:1", "java%0Ascript:alert%281%29", "https://example.com", "https://example.com/main.rs#L10",
    "file:///tmp/%00secret", "file:///tmp/a?query", "file:///tmp/a#script", "file:///tmp/a#L0", "a\nb",
    "src/a.rs:0", "src/a.rs:4294967296", "src/a.rs:99999999999999999999",
    "src/a.rs#L0", "src/a.rs#L1:0", "src/a.rs#L4294967296", "src/a.rs#L1:4294967296", "#L10",
    "src/a.rs:2#L3", "file:///work/main.rs:2#L3",
    "guide.md#L0", "guide.md#chapter:2", "guide.md:2#chapter", "guide.md#chapter#L2",
    "guide.md#%00", "guide.md#%GG", "guide.md#%2F", "file:///work/guide.md:2#chapter",
  ])("rejects invalid target %s", (value) => {
    expect(parseFileLink(value)).toBeNull();
  });

  it("decodes Markdown paths and anchors independently", () => {
    expect(parseFileLink("a%20b%23c.md#%E6%B5%8B%E8%AF%95", "markdown")).toEqual({
      path: "a b#c.md", line: null, column: null, anchor: "测试",
    });
    expect(parseFileLink("guide.md%23draft", "markdown")?.path).toBe("guide.md#draft");
    expect(parseFileLink("engine%2Emd#setup", "markdown")).toMatchObject({ path: "engine.md", anchor: "setup" });
    expect(decodeMarkdownAnchor("%2520")).toBe("%20");
  });

  it.each(['"my guide.md"#chapter', "'my guide.md#chapter'"])("detects a Markdown heading on a quoted path in %s", (link) => {
    const text = "See " + link + ".";
    const [detected] = detectFileLinks(text);
    expect(text.slice(detected.start, detected.end)).toBe(detected.text);
    expect(parseFileLink(detected.text)).toEqual({ path: "my guide.md", anchor: "chapter", line: null, column: null });
  });

  it("keeps the location in the clickable text and excludes diagnostic punctuation", () => {
    const text = 'src/main.rs:10: error in "a folder/main.rs#L2:1", README.md#L3. https://example.com/main.rs#L4';
    const links = detectFileLinks(text);
    expect(links.map(({ text, file }) => [text, file])).toEqual([
      ["src/main.rs:10", { path: "src/main.rs", line: 10, column: null }],
      ["a folder/main.rs#L2:1", { path: "a folder/main.rs", line: 2, column: 1 }],
      ["README.md#L3", { path: "README.md", line: 3, column: null }],
    ]);
    for (const link of links) expect(text.slice(link.start, link.end)).toBe(link.text);
  });

  it("detects quoted HTML filenames with spaces and non-ASCII characters", () => {
    const links = detectFileLinks('"my page.html" 报告.HTM:2');
    expect(links.map(({ file }) => file)).toEqual([
      { path: "my page.html", line: null, column: null },
      { path: "报告.HTM", line: 2, column: null },
    ]);
  });

  it.each(['"my page.html":10:3', "'report.htm'#L10:3"])("keeps a source location outside the quotes in %s", (link) => {
    const text = `error in ${link}: no such element`;
    const [found] = detectFileLinks(text);
    expect(text.slice(found.start, found.end)).toBe(link);
    expect(parseFileLink(found.text)).toEqual({ path: link.slice(1, link.lastIndexOf(link[0])), line: 10, column: 3 });
  });

  it("keeps web links separate and finds quoted paths, dotfiles and diagnostic locations", () => {
    const text = 'error in src/main.rs:12:3, "a folder/readme.md" .gitignore https://example.com/main.rs';
    const links = detectFileLinks(text);
    expect(links.map((link) => link.file)).toEqual([
      { path: "src/main.rs", line: 12, column: 3 },
      { path: "a folder/readme.md", line: null, column: null },
      { path: ".gitignore", line: null, column: null },
    ]);
    for (const link of links) expect(text.slice(link.start, link.end)).toBe(link.text);
  });
});
