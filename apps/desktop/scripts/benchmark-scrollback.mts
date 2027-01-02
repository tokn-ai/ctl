// From the repository root after pnpm install
// pnpm --filter ctmux-app exec node scripts/benchmark-scrollback.mts [verify|near|walk|lines|jumps|dense|stream ...]
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { build } from "vite";

const root = resolve(import.meta.dirname, "..");
const scripts = join(import.meta.dirname, "scrollback");
const target = resolve(root, "../../target/scrollback-bench");
const scenarios = ["verify", "near", "walk", "lines", "jumps", "dense", "stream"];
const requested = process.argv.slice(2);
const repeats = Number(process.env.REPEATS ?? 1);
if (!Number.isSafeInteger(repeats) || repeats < 1 || requested.some(name => !scenarios.includes(name))) {
  throw Error("Use a positive REPEATS and a subset of " + scenarios.join(", "));
}

mkdirSync(target, { recursive: true });
const outDir = mkdtempSync(join(target, "run-"));
try {
  await build({ root, configFile: false, logLevel: "error", define: { "process.env.NODE_ENV": '"production"' }, build: {
    outDir, target: "es2022", lib: {
      entry: join(scripts, "browser.ts"), formats: ["iife"], name: "Scrollback", fileName: () => "bench.js",
      cssFileName: "bench",
    },
  } });
  const readers = ["full", "xterm", "direct"];
  for (let run = 1; run <= repeats; ++run) {
    for (const scenario of requested.length ? requested : scenarios) {
      let reference: string | undefined;
      for (const reader of readers) {
        const env = {
          ...process.env, HOME: outDir, TMPDIR: outDir, XDG_CACHE_HOME: outDir,
          XDG_CONFIG_HOME: outDir, XDG_DATA_HOME: outDir, XDG_RUNTIME_DIR: outDir,
          GDK_BACKEND: "x11", WEBKIT_DISABLE_DMABUF_RENDERER: "1", LIBGL_ALWAYS_SOFTWARE: "1",
        };
        const output = execFileSync("dbus-run-session", [
          "--", "python3", "-B", join(scripts, "webkit.py"), outDir, scenario, reader,
        ], { encoding: "utf8", env, stdio: ["ignore", "pipe", "pipe"] });
        const line = output.split("\n").find(line => line.startsWith("{"));
        if (!line) throw Error(output);
        const { check, ...metrics } = JSON.parse(line);
        console.log(JSON.stringify({ run, scenario, reader, ...metrics, check }));
        if (scenario === "verify") {
          if (!check || reference && reference !== check) throw Error("Mismatch in " + reader);
          reference = check;
        }
      }
    }
    readers.push(readers.shift()!);
  }
} finally {
  rmSync(outDir, { recursive: true, force: true });
}
