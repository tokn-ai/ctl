// Gradle and Xcode select the architectures. Cargo handles incremental builds.
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");
const [platform, mode, output, targets, ndk] = process.argv.slice(2);
if (!mode || !output || !targets?.trim()) {
  throw new Error("Expected a platform, build mode, output directory and target architectures");
}
const profile = mode.toLowerCase().startsWith("debug") ? "debug" : "release";
const targetDir = resolve(root, process.env.CARGO_TARGET_DIR ?? "target/mobile/cargo");
const env: NodeJS.ProcessEnv = { ...process.env, CARGO_TARGET_DIR: targetDir };

function run(command: string, ...args: string[]) {
  const result = spawnSync(command, args, { cwd: root, env, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} failed (${result.signal ?? result.status})`);
}

function compile(target: string, library: string) {
  const flags = profile === "release" ? ["--release"] : [];
  run("cargo", "build", "--locked", "-p", "ctl-mobile", "--target", target, ...flags);
  return join(targetDir, target, profile, library);
}

if (platform === "android") {
  const toolchains: Partial<Record<NodeJS.Platform, string>> = {
    linux: "linux-x86_64",
    darwin: "darwin-x86_64",
    win32: "windows-x86_64",
  };
  const toolchain = toolchains[process.platform];
  if (!toolchain || !ndk) throw new Error("Android NDK toolchain is missing");
  const bin = join(ndk, "toolchains", "llvm", "prebuilt", toolchain, "bin");
  const suffix = process.platform === "win32" ? ".exe" : "";
  // Flutter platform -> Android ABI, Rust target, NDK clang prefix.
  const platforms: Record<string, [string, string, string]> = {
    "android-arm64": ["arm64-v8a", "aarch64-linux-android", "aarch64-linux-android"],
    "android-x64": ["x86_64", "x86_64-linux-android", "x86_64-linux-android"],
    "android-arm": ["armeabi-v7a", "armv7-linux-androideabi", "armv7a-linux-androideabi"],
  };
  for (const arch of targets.split(",")) {
    if (!Object.hasOwn(platforms, arch)) throw new Error(`Unsupported Android target ${arch}`);
    const [abi, target, clang] = platforms[arch];
    const id = target.replaceAll("-", "_");
    const cc = join(bin, clang + "24-clang" + (suffix ? ".cmd" : ""));
    env["CC_" + id] = cc;
    env["AR_" + id] = join(bin, "llvm-ar" + suffix);
    env["CARGO_TARGET_" + id.toUpperCase() + "_LINKER"] = cc;
    const library = compile(target, "libctl_mobile.so");
    mkdirSync(join(output, abi), { recursive: true });
    run(join(bin, "llvm-strip" + suffix), "--strip-debug", "-o", join(output, abi, "libctl_mobile.so"), library);
  }
} else if (platform === "ios") {
  const device = process.env.PLATFORM_NAME === "iphoneos";
  const libraries = targets.trim().split(/\s+/).map((arch) => {
    if (arch === "x86_64" && !device) return compile("x86_64-apple-ios", "libctl_mobile.a");
    if (arch !== "arm64") throw new Error(`Unsupported iOS target ${arch}`);
    return compile(device ? "aarch64-apple-ios" : "aarch64-apple-ios-sim", "libctl_mobile.a");
  });
  mkdirSync(output, { recursive: true });
  const dest = join(output, "libctl_mobile.a");
  if (libraries.length === 1) copyFileSync(libraries[0], dest);
  else run("xcrun", "lipo", "-create", ...libraries, "-output", dest);
} else {
  throw new Error("Expected android or ios");
}
