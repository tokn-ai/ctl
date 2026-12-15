import { describe, expect, it } from "vitest";
import { cargoProgress, oscProgress } from "./signals";

describe("Cargo build status", () => {
  it("uses the latest build status on the live screen", () => {
    const finished = "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.14s";
    const active = "    Building [===>     ] 2/3: crate, example";
    expect(cargoProgress([finished, active, ""])).toBe(66);
    expect(cargoProgress([finished, "  Checking example v1.0.0"])).toBe("indeterminate");
    expect(cargoProgress([active, finished])).toBe("done");
    expect(cargoProgress([active, "error: could not compile `example`"])).toBe("done");
    expect(cargoProgress(["Building [    ] 0/5"])).toBe(0);
    expect(cargoProgress(["Building [====] 5/5"])).toBe(100);
  });

  it("rejects stray fractions, invalid counters and unrelated output", () => {
    expect(cargoProgress(["test 3/5", "Building [text] 1/2", "example: Building [=>] 1/2"])).toBeNull();
    expect(cargoProgress(["Building [   ] 3/0"])).toBeNull();
    expect(cargoProgress(["Building [===] 4/3"])).toBeNull();
    expect(cargoProgress(["Building [=> ] 4/3.5"])).toBeNull();
  });

  it("reads the payload delivered to an xterm OSC 9 handler", () => {
    expect(oscProgress("4;1;0")).toBe(0);
    expect(oscProgress("4;1;100")).toBe(100);
    expect(oscProgress("4;4;32")).toBe(32);
    expect(oscProgress("4;3")).toBe("indeterminate");
    expect(oscProgress("4;3;0")).toBe("indeterminate");
    expect(oscProgress("4;2;10")).toBe("done");
    expect(oscProgress("4;0;")).toBe("done");
    expect(oscProgress("4;0")).toBe("done");
  });

  it.each(["9;4;1;10", "4;1;", "4;1;101", "4;1;-2", "4;1;1.5", "4;1;50;", "4;9", "text"])(
    "ignores other or malformed OSC payloads such as %s", (payload) => {
      expect(oscProgress(payload)).toBeNull();
    },
  );
});
