import { describe, expect, it } from "vitest";
import { folderState } from "../../lib/shellState";
import { cargoProgress, foregroundApp, htopCpu, oscProgress } from "./appSignals";

describe("foreground application", () => {
  const running = { ...folderState(null), prompt_phase: "running" as const };

  it.each([
    ["htop", "htop"],
    ["tools/CARGO.EXE", "cargo"],
    ["codex", "codex"],
    ["codex-aarch64-apple-darwin", "codex"],
    ["codex-x86_64-unknown-linux-musl", "codex"],
    ["codex-x86_64-un", "codex"],
    ["codex-aarch64-u", "codex"],
    ["codex-helper", null],
    ["htop-wrapper", null],
  ])("recognizes %s without shell integration", (name, app) => {
    expect(foregroundApp({ ...folderState(null), foreground_process_name: name })).toBe(app);
  });

  it.each([
    ["htop --tree", "htop"],
    ["sudo -u test env TERM=xterm htop", "htop"],
    ["env RUSTFLAGS='-C opt-level=1' cargo +nightly build", "cargo"],
    ["command -- './tool chain/cargo' check", "cargo"],
    ["rustup run stable cargo test", "cargo"],
    ["codex resume", "codex"],
    ["node ./bin/codex.js", "codex"],
    ["npx --yes @openai/codex", "codex"],
    ["pnpm exec codex", "codex"],
    ["echo cargo build", null],
    ["grep htop file", null],
    ["cat ./codex", null],
    ["printf 'cargo' && htop", null],
    ["node ./team-codex.js", null],
    ["cargo-helper", null],
  ])("uses only a directly launched command in %s", (command, app) => {
    expect(foregroundApp({ ...running, running_command: command })).toBe(app);
  });

  it("prefers a native process, falls back through a shim and ignores stale commands", () => {
    const shell = { ...running, running_command: "codex" };
    expect(foregroundApp({ ...shell, foreground_process_name: "node" })).toBe("codex");
    expect(foregroundApp({ ...shell, foreground_process_name: "htop" })).toBe("htop");
    expect(foregroundApp({ ...shell, foreground_process_name: "vim" })).toBeNull();
    expect(foregroundApp({ ...shell, prompt_phase: "editing" })).toBeNull();
    expect(foregroundApp(null)).toBeNull();
  });
});

describe("htop CPU meters", () => {
  it("prefers a displayed overall reading and ignores memory, task and frequency figures", () => {
    expect(htopCpu(["  0[||| 30%]  1[    0%]", "Avg[|| 10.5% 2100MHz] Mem[||| 71%]"])).toBe(10.5);
    expect(htopCpu(["CPU[   0.0%]"])).toBe(0);
    expect(htopCpu(["CPU[||||100.0%]"])).toBe(100);
  });

  it("averages only online cores with valid values across rows and columns", () => {
    expect(htopCpu([
      "  0[|||     20,5%]  2[     offline]",
      "  1[||||||| 80.5%]  3[         101%]",
    ])).toBe(50.5);
    expect(htopCpu([" 0A[  10%]   0B[  20%]    CPU 1[ 0%]"])).toBe(10);
  });

  it("rejects unlabelled values, invalid percentages and incomplete bars", () => {
    expect(htopCpu(["PID USER CPU% MEM%", "3 task 42.0% 2%", "Mem[80%] Swp[2%]"])).toBeNull();
    expect(htopCpu(["CPU[1000%]  1[  -1%]  2[1.5GHz]", "Avg[10%"])).toBeNull();
  });
});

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
