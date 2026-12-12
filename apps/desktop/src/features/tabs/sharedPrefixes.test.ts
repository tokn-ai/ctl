import { describe, expect, it } from "vitest";
import { hostLabelOffsets } from "./sharedPrefixes";

describe("host labels in tabs", () => {
  it("finds differences at the start, middle or end regardless of order or duplicate tabs", () => {
    const names = ["Build pool 01", "Build jobs 01", "Build pool 01", "Test pool 01", "Build pool 02"];
    const offsets = hostLabelOffsets(names);
    expect(offsets).toEqual(hostLabelOffsets(names.reverse()));
    expect([...offsets].map(([name, offset]) => name.slice(offset))).toEqual([
      " jobs 01", "1", "2", "Test pool 01",
    ]);
  });

  it("keeps a host that is the entire prefix of another and ignores repeats of a single host", () => {
    expect(hostLabelOffsets(["dev", "dev-alt"]).get("dev")).toBe(3);
    expect(hostLabelOffsets(["dev", "dev"]).get("dev")).toBe(0);
  });

  it.each([
    ["node-👩‍💻", "node-👩‍🎨"],
    ["node-e\u0301", "node-e\u0300"],
    ["node-😀", "node-😃"],
  ])("does not split a grapheme in %s or %s", (a, b) => {
    expect([...hostLabelOffsets([a, b]).values()]).toEqual([5, 5]);
  });
});
