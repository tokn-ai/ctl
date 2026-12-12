import { describe, expect, it } from "vitest";
import { tabDirectoryLabels } from "./tabDirectories";

function labels(...directories: (string | null)[]) {
  return tabDirectoryLabels(directories.map((directory) => ({ host_key: "local", directory })))
    .map((label) => label?.suffix ?? null);
}

describe("tab directory labels", () => {
  it("keeps roots, home and absent paths intact", () => {
    expect(labels("/", "~", "C:\\", "D:/", null)).toEqual(["/", "~", "C:\\", "D:/", null]);
  });

  it("expands only as far as needed, independent of repeated tabs in one folder", () => {
    expect(labels("~/one/lib/src", "~/two/lib/src", "~/other/src", "~/one/lib/src/", "~/work/app"))
      .toEqual(["one/lib/src", "two/lib/src", "other/src", "one/lib/src", "app"]);
  });

  it("preserves original separators, drive letters, and network share names", () => {
    expect(labels("C:\\work\\src", "D:\\work\\src\\", "\\\\server\\share\\src", "~/文档/项目/"))
      .toEqual(["C:\\work\\src", "D:\\work\\src", "share\\src", "项目"]);
    expect(labels("/work/a\\b", "C:\\work/sub\\folder")).toEqual(["a\\b", "folder"]);
  });

  it("retains the root when one directory is the entire suffix of another", () => {
    expect(labels("/src", "~/src", "/projects/src")).toEqual(["/src", "~/src", "projects/src"]);
  });

  it("keeps identical names on different hosts short", () => {
    expect(tabDirectoryLabels([
      { host_key: "local", directory: "/one/src" },
      { host_key: "remote", directory: "/two/src" },
    ]).map((label) => label?.suffix)).toEqual(["src", "src"]);
  });

  it("prefers the less repetitive end of each distinguishing component", () => {
    const directories = [
      "~/shop/service-deployment-01/src", "~/shop/service-deployment-02/src",
      "~/shop/frontend-integration-tests/lib", "D:\\shop\\backend-integration-tests\\lib",
      "~/shop/other/lib", "~/shop/other/lib",
    ];
    const values = tabDirectoryLabels(directories.map((directory) => ({ host_key: "shop", directory })));
    expect(values.slice(0, 4)).toEqual([
      { suffix: "service-deployment-01/src", keep_start: false },
      { suffix: "service-deployment-02/src", keep_start: false },
      { suffix: "frontend-integration-tests/lib", keep_start: true },
      { suffix: "backend-integration-tests\\lib", keep_start: true },
    ]);
  });
});
