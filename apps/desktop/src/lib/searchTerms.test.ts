import { describe, expect, it } from "vitest";
import { searchFragment, searchTerms } from "./searchTerms";

describe("search result context", () => {
  it.each([
    ["~/QA/Hotfix #3/log", "HOTFIX #3", "Hotfix #3"],
    ["~/Projects/client/src", "build Ｐｒｏｊｅｃｔｓ src", "Projects"],
    ["~/项目/组件库", "组件", "组件"],
    ["~/cafe\u0301/log", "café", "cafe\u0301"],
    ["~/cafe\u0301/Report", "report", "Report"],
    ["~/oﬃce/src", "ff", "ﬃ"],
    ["~/👩‍💻/src", "💻", "👩‍💻"],
  ])("preserves original text when highlighting %s for %s", (path, query, expected) => {
    expect(searchTerms(query, "en")?.("build", path)).toBe(true);
    const fragment = searchFragment(path, query, "en")!;
    expect(fragment.match).toBe(expected);
    expect(fragment.before + fragment.match + fragment.after).toBe(path);
  });

  it("prefers the last occurrence, closest to the leaf", () => {
    expect(searchFragment("src/tools/src", "src")).toEqual({ before: "src/tools/", match: "src", after: "" });
  });

  it("leaves paths alone for a blank query or a match in another field", () => {
    expect(searchFragment("~/tools", "  ")).toBeNull();
    expect(searchFragment("~/tools", "build")).toBeNull();
  });
});
