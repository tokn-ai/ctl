import { describe, expect, it } from "vitest";
import { searchRanges, searchTerms } from "./searchTerms";

describe("search result context", () => {
  it.each([
    ["~/QA/Hotfix #3/log", "HOTFIX #3", ["Hotfix #3"]],
    ["~/Projects/client/src", "build Ｐｒｏｊｅｃｔｓ src", ["Projects", "src"]],
    ["~/项目/组件库", "组件", ["组件"]],
    ["~/cafe\u0301/log", "café", ["cafe\u0301"]],
    ["~/cafe\u0301/Report", "report", ["Report"]],
    ["~/oﬃce/src", "ff", ["ﬃ"]],
    ["~/👩‍💻/src", "💻", ["👩‍💻"]],
    ["checkout", "out check", ["check", "out"]],
    ["checkout", "Check CKOU out check", ["checkout"]],
    ["Aﬃx 👩‍💻", "fi af 👩 💻", ["Aﬃ", "👩‍💻"]],
  ] as const)("preserves original text when highlighting %s for %s", (path, query, expected) => {
    expect(searchTerms(query, "en")?.("build", path)).toBe(true);
    const hits = searchRanges(path, query, "en");
    expect(hits.map(({ start, end }) => path.slice(start, end))).toEqual(expected);
  });

  it("prefers the last occurrence, closest to the leaf", () => {
    expect(searchRanges("src/tools/src", "src")).toEqual([{ start: 10, end: 13 }]);
  });

  it("leaves paths alone for a blank query or a match in another field", () => {
    expect(searchRanges("~/tools", "  ")).toEqual([]);
    expect(searchRanges("~/tools", "build")).toEqual([]);
  });
});
