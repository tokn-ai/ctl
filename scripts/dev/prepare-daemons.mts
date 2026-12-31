import { resolve } from "node:path";
import { runBuildCommand } from "./build-command.mts";
import { buildDaemons, DaemonBuildError } from "./daemon-build.mts";
import { prepareDevelopment, DevelopmentPreparationError } from "./ctlup-development.mts";
import { nativeVpnWorker } from "./vpnd.mts";

try {
  if (process.platform === "win32") {
    const cwd = process.cwd(), env = process.env, args = process.argv.slice(2);
    const rustc = env.RUSTC ?? env.CARGO_BUILD_RUSTC ?? "rustc";
    const host = /^host: (\S+)$/m.exec((await runBuildCommand(rustc, ["-vV"], { cwd, env })).stdout)?.[1];
    if (!host) throw new Error("Could not identify the Rust host for vpnd");
    const cache = resolve(cwd, env.CARGO_TARGET_DIR ?? "target");
    const worker = await nativeVpnWorker(cwd, cwd, host, cache, env, runBuildCommand, args);
    await buildDaemons(args, cwd, { ...env, CTL_BUNDLE_VPND: worker });
  } else {
    const prepared = await prepareDevelopment(process.argv.slice(2), process.cwd(), process.env);
    await prepared.close();
  }
} catch (error) {
  if ((error instanceof DaemonBuildError || error instanceof DevelopmentPreparationError) && error.compilation_failed) {
    console.error(`error: could not compile local components (${error.message})`);
    process.exitCode = 101;
  } else {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  }
}
