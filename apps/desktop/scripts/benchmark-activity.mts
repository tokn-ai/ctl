// node apps/desktop/scripts/benchmark-activity.mts [desktop source directory]
//
// Compare another worker-based revision with the same harness and dependencies.
// From the repository root after pnpm install, run in a subshell:
// (
//   set -eu
//   mkdir -p target
//   base=$(mktemp -d target/ctmux-activity-base.XXXXXX)
//   trap 'rm -rf "$base"' EXIT
//   git archive 53c33732:apps/desktop src | tar -x -C "$base"
//   ln -s "$PWD/apps/desktop/node_modules" "$base/node_modules"
//   node apps/desktop/scripts/benchmark-activity.mts "$base"
//   node apps/desktop/scripts/benchmark-activity.mts
// )
//
// Each scenario replays five writes per pane every 50 ms for 60 simulated seconds.
// The clock waits for worker replies between ticks, leaving delayed timers armed.
// Redraws change Cargo and htop rows alongside a steady Codex footer. Statuses
// send Cargo progress at 20 Hz and Codex state at 4 Hz. Bursts mix progress,
// unrelated notifications, and ordered Codex prompts. Shell has no matching app.
// xterm's rows and the clock are synthetic. Node worker_threads provide real
// asynchronous scheduling and structured cloning in place of the browser.
import { createHash } from "node:crypto";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { mock } from "node:test";
import { pathToFileURL } from "node:url";
import { serialize } from "node:v8";
import { isMainThread, parentPort, Worker, workerData } from "node:worker_threads";
import type { Terminal } from "@xterm/xterm";
import type { PaneUpdate } from "../src/features/terminal/TabActivityContext";
import type { ShellStateSummary } from "../src/lib/types";

const programs = ["cargo", "codex", "htop"];
const cases = { redraws: programs, statuses: ["cargo", "codex"], bursts: ["cargo", "codex"], shell: ["sh"] };
type Scenario = keyof typeof cases;

if (isMainThread) {
  const target = resolve(import.meta.dirname, "../../../target/ctmux-activity-bench");
  mkdirSync(target, { recursive: true });
  const outDir = mkdtempSync(join(target, "run-"));
  try {
    const { build } = await import("vite");
    const root = resolve(process.argv[2] ?? join(import.meta.dirname, ".."));
    const entries = ["activityReader", "paneActivity", "extensions/workerPool", ...programs.map(id => `extensions/${id}/worker`)];
    const entry = Object.fromEntries(entries.map(name => [name, join(root, "src/features/terminal", name + ".ts")]));
    await build({ root, configFile: false, logLevel: "error", build: {
      outDir, target: "esnext", lib: { entry, formats: ["es"], fileName: (_, name) => name + ".mjs" },
    } });
    await benchmark(pathToFileURL(outDir + "/"));
  } finally {
    rmSync(outDir, { recursive: true, force: true });
  }
} else {
  Object.assign(globalThis, { self: globalThis, postMessage: (data: unknown) => parentPort!.postMessage(data) });
  await import(workerData);
  parentPort!.on("message", (data) => self.onmessage!({ data } as MessageEvent));
  parentPort!.postMessage("ready");
}

async function benchmark(base: URL) {
  const load = (name: string) => import(new URL(name + ".mjs", base).href);
  const { ActivityReader }: typeof import("../src/features/terminal/activityReader") = await load("activityReader");
  const { PaneActivity }: typeof import("../src/features/terminal/paneActivity") = await load("paneActivity");
  const { ActivityWorkerPool }: typeof import("../src/features/terminal/extensions/workerPool") = await load("extensions/workerPool");

  for (const scenario of Object.keys(cases) as Scenario[]) {
    const emptyCounts = () => ({ writes: 0, reads: 0, updates: 0, unread: 0, requests: 0, replies: 0, sent_bytes: 0, returned_bytes: 0 });
    let counts = emptyCounts();
    let inspect = false;
    const traces: Record<string, PaneUpdate[]> = {};
    const latest: Record<string, PaneUpdate["activity"]> = {};
    const workers = new Map<string, Worker>();
    let pending = 0;
    let resume: () => void;
    const pool = new ActivityWorkerPool(id => {
      const worker = workers.get(id)!;
      const port = {
        onmessage: (_: { data: unknown }) => {},
        postMessage(data: unknown) {
          counts.requests++;
          if (inspect) counts.sent_bytes += serialize(data).byteLength;
          pending++;
          worker.postMessage(data);
        },
        terminate() { throw new Error("Unexpected worker shutdown"); },
      };
      worker.on("message", data => {
        counts.replies++;
        if (inspect) counts.returned_bytes += serialize(data).byteLength;
        port.onmessage({ data });
        if (--pending === 0) resume();
      });
      return port as unknown as globalThis.Worker;
    });

    function pane(name: string) {
      const handlers = new Map<number, (value: string) => void>();
      let text = "";
      const row = { translateToString: () => text };
      const line = ".".repeat(75);
      const filler = { translateToString: () => line };
      const reader = new ActivityReader({
        parser: { registerOscHandler: (code: number, handler: (value: string) => void) => handlers.set(code, handler) },
        onTitleChange() {},
        rows: 40,
        buffer: { active: { cursorY: 39, baseY: 0, getLine: (index: number) => {
          if (index === 39) counts.reads++;
          return index === 39 ? row : filler;
        } } },
      } as unknown as Terminal);
      traces[name] = [];
      const tracker = new PaneActivity(update => {
        counts.updates++;
        if (update.unread) counts.unread++;
        if (update.activity !== undefined) latest[name] = update.activity;
        if (inspect) traces[name].push(update);
      }, undefined, pool);
      const shell = { foreground_process_name: name } as ShellStateSummary;
      tracker.syncShell(shell, undefined);
      return (line: string, code?: number, payload?: string) => {
        text = line;
        counts.writes++;
        reader.recording = true;
        if (code) handlers.get(code)!(payload!);
        reader.recording = false;
        tracker.observe(shell, reader, true);
      };
    }

    const now = performance.now;
    try {
      for (const id of cases[scenario]) {
        if (id === "sh") continue;
        workers.set(id, new Worker(import.meta.filename, { workerData: new URL(`extensions/${id}/worker.mjs`, base).href }));
      }
      await Promise.all([...workers.values()].map(worker => once(worker, "message")));
      mock.timers.enable({ apis: ["Date", "setTimeout"] });
      performance.now = () => Date.now();
      const [first, codex, htop] = cases[scenario].map(pane);
      const states = ["working", "blocked:kind=question", "working", "blocked:kind=permission", "working", "working", "done", "idle"];
      const burst = ["working", "blocked:kind=question", "blocked:kind=permission", "done", "idle"];
      // Keep workers and panes warm across simulated minutes. Inspect a separate
      // replay so V8 serialization and per-pane trace collection don't affect CPU.
      const cpu_samples: number[] = [];
      const main_samples: number[] = [];
      for (let run = 0; run < 8; run++) {
        counts = emptyCounts();
        inspect = run === 7;
        const cpu = process.cpuUsage();
        const main = process.threadCpuUsage();
        for (let tick = 0; tick < 1200; tick++) {
          mock.timers.tick(50);
          for (let i = 0; i < 5; i++) {
            if (scenario === "shell") first("ordinary shell output");
            else if (scenario === "redraws") {
              first(`Building [==> ] ${tick % 100}/100`);
              codex("Working (1s • esc to interrupt)");
              htop(`CPU[ ${tick % 100}%]`);
            } else {
              const busy = scenario === "bursts";
              const progress = (busy ? tick * 5 + i : tick) % 100;
              const status = busy ? tick % 10 === 0 && burst[i] : !i && tick % 5 === 0 && states[tick / 5 % 8];
              if (busy && i === 1) first("", 9, "unrelated notification");
              else if (busy || !i) first("", 9, progress === 99 ? "4;0" : "4;1;" + progress);
              else first("");
              if (status) codex("", 7501, "app=codex:state=" + status);
              else codex("");
            }
          }
          if (pending) await new Promise<void>(resolve => { resume = resolve; });
        }
        const { user, system } = process.cpuUsage(cpu);
        const thread = process.threadCpuUsage(main);
        if (run >= 2 && !inspect) {
          cpu_samples.push((user + system) / 1000);
          main_samples.push((thread.user + thread.system) / 1000);
        }
      }
      // Worker completion order across panes can vary. Hash each pane's ordered
      // updates and final state independently, including a steady running state.
      const digest = Object.fromEntries(Object.entries(traces).map(([id, updates]) =>
        [id, createHash("sha256").update(JSON.stringify([updates, latest[id]])).digest("hex").slice(0, 16)]));
      const median = (numbers: number[]) => numbers.sort((a, b) => a - b)[2];
      console.log(JSON.stringify({ scenario, ...counts, digest, cpu_ms: median(cpu_samples), main_ms: median(main_samples) }));
    } finally {
      performance.now = now;
      mock.timers.reset();
      await Promise.all([...workers.values()].map(worker => worker.terminate()));
    }
  }
}
