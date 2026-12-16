import { describe, expect, it } from "vitest";
import { folderState } from "../../lib/shellState";
import { foregroundExtension } from "./foregroundExtension";

function foregroundApp(shell: Parameters<typeof foregroundExtension>[0]) {
  return foregroundExtension(shell)?.id ?? null;
}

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
