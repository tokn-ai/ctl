import { describe, expect, it } from "vitest";
import { directoryParts } from "./directory";

describe("directoryParts", () => {
  it.each([
    ["/", ["/"]],
    ["~", ["~"]],
    ["~/项目/文档", ["~", "/项目", "/文档"]],
    ["/work//client/src///", ["/work", "//client", "/src///"]],
    ["/work/a\\b/src", ["/work", "/a\\b", "/src"]],
    ["C:\\", ["C:\\"]],
    ["C:\\work/client\\src", ["C:", "\\work", "/client", "\\src"]],
    ["\\\\server\\share\\src\\", ["\\\\server", "\\share", "\\src\\"]],
  ] as const)("keeps whole components and separators in %s", (directory, expected) => {
    expect(directoryParts(directory)).toEqual(expected);
  });

  it("uses the original Windows path to split a relative display label", () => {
    expect(directoryParts("D:\\work\\client\\src", "client\\src")).toEqual(["client", "\\src"]);
  });
});
