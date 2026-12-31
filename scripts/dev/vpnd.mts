import { lstat } from "node:fs/promises";
import { join, resolve } from "node:path";
import type { BuildCommandRunner } from "./build-command.mts";
import { selectDaemonBuildArguments } from "./daemon-build.mts";

// Build the worker first so the installed ctld is self contained, including
// when its binary is subsequently moved into a signed application package.
export async function nativeVpnWorker(
  workspace: string, cwd: string, host: string, cache: string, env: NodeJS.ProcessEnv,
  run: BuildCommandRunner, cargo_args: string[] = [],
): Promise<string> {
  if (env.CTL_BUNDLE_VPND) return env.CTL_BUNDLE_VPND;
  const selected = selectDaemonBuildArguments(cargo_args);
  const args = ["build", "--manifest-path", join(workspace, "Cargo.toml"), "--package", "vpnd", "--target", host, "--target-dir", cache,
    "--message-format=json-render-diagnostics", selected.includes("--frozen") ? "--frozen" : "--locked"];
  // A native GNU worker can also be embedded in the development musl broker.
  // Keep the user's Cargo config, download policy and parallelism.
  for (let index = 0; index < selected.length; index++) {
    const arg = selected[index]!;
    if (["--config", "--jobs", "-j"].includes(arg)) args.push(arg, selected[++index]!);
    else if (arg === "--offline" || arg === "--release" || /^(--config=|--jobs=|-j.)/.test(arg)) args.push(arg);
  }
  const workerEnv: NodeJS.ProcessEnv = {
    ...env, CARGO_PROFILE_DEV_DEBUG: "0", CARGO_PROFILE_DEV_STRIP: "debuginfo", CARGO_PROFILE_RELEASE_STRIP: "debuginfo",
  };
  if (host.endsWith("-windows-msvc")) {
    workerEnv.CL = [env.CL, `/I"${join(workspace, "vpnd", "windows")}"`].filter(Boolean).join(" ");
  }
  const { stdout } = await run("cargo", args, { cwd, env: workerEnv, stream_stderr: true });
  const binaries = new Set<string>();
  for (const line of stdout.split("\n")) {
    let message;
    try { message = JSON.parse(line); } catch { continue; }
    if (message?.reason === "compiler-artifact" && message.target?.name === "vpnd" &&
      message.target.kind?.includes("bin") && !message.profile?.test && typeof message.executable === "string") {
      binaries.add(resolve(cwd, message.executable));
    }
  }
  if (binaries.size !== 1) throw new Error("Cargo must report exactly one native vpnd executable");
  const path = [...binaries][0]!;
  const stat = await lstat(path);
  if (!stat.isFile() || stat.size === 0 || stat.size > 128 * 1024 * 1024) throw new Error("Invalid development vpnd executable");
  return path;
}
