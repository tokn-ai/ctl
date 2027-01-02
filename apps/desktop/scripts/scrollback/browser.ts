import "../../src/App.css";
import { XtermRenderer } from "../../src/features/terminal/XtermRenderer";
import type { TerminalHistoryRow } from "../../src/lib/types";
import { Pages, type Reader, width, height, tail, depth, join, stride } from "./pages";
import { verify } from "./verify";

const bridge = window as Window & typeof globalThis & {
  config: { scenario: string; reader: Reader; prefetch: boolean; font: number };
  webkit: { messageHandlers: { bench: { postMessage(body: string): void } } };
  receive(id: number, text: string): void;
  captured(): void;
};
const { reader, scenario, prefetch, font } = bridge.config;
const report = (event: string, data: object = {}) =>
  bridge.webkit.messageHandlers.bench.postMessage(JSON.stringify({ event, ...data }));
const clock = () => Math.round(performance.now());
const frame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
const wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));
const tag = (n: number) => "build " + String(n).padStart(5, "0");
const size = { columns: width, rows: height, pixel_width: null, pixel_height: null };
const encoder = new TextEncoder();
const payload = encoder.encode(Array.from({ length: height }, (_, i) =>
  "\x1b[32m" + tag(depth + i) + " " + "crate compilation step completed".padEnd(48) + "\x1b[0m").join("\r\n"));

const pending = new Map<number, (lines: TerminalHistoryRow[]) => void>();
let requests = 0, rows = 0;
bridge.receive = (id, text) => {
  pending.get(id)!(JSON.parse(text));
  pending.delete(id);
};
async function read(first: number, count: number) {
  if (count <= 0 || first < 0 || first + count > depth || (reader !== "full" && count > 512)) {
    throw Error("Out-of-bounds read");
  }
  rows += count;
  const lines = await new Promise<TerminalHistoryRow[]>(resolve => {
    pending.set(++requests, resolve);
    report("read", { id: requests, first, count });
  });
  if (lines.length !== count) throw Error("Short read");
  return lines;
}

const steps = (start: number, count: number, delta: number) =>
  Array.from({ length: count }, (_, i) => start - i * delta);
function positions() {
  switch (scenario) {
    case "near": return [0, -1, -2, -3, -4, -3, -2, -1, 0, 1, 2, 3, 4].map(n => 1234 + n * height);
    case "lines": return steps(9450, 480, 1);
    case "jumps": return [4312, 6157, 195, 8213, 999, 3700, 7345, 2715, 9600, 609, 3351, 940];
    case "stream": return steps(9450, 160, height);
    default: return [...steps(join - 1, Math.ceil((join - 1) / height), height), 0];
  }
}

async function run() {
  const host = document.createElement("div");
  host.className = "terminal-container";
  document.body.append(host);
  const replies: string[] = [];
  const app = new XtermRenderer(host, (bytes, reply) => {
    if (!reply) throw Error("Unexpected terminal input");
    replies.push(new TextDecoder().decode(bytes));
  }, size);
  app.setFontSize(font);
  const hit = 1266;
  let findId: number | undefined;
  app.bindHistoryRequest(async (_count, id) => { findId = id; }, true, async (_, action) => {
    if (action.kind === "page") return { rows: await read(action.first, action.count) };
    const start = (hit - join) * width;
    return action.kind === "search" ? { ranges: [start, start + tag(hit).length] } : null;
  });
  const pane = app["active"]!;
  const live = () => app["adapters"].get(pane.container)!;
  const install = async (count: number, id?: number) => {
    const snapshot_id = id ? "find" : String(count);
    const total = id ? depth : count;
    const rows = await read(depth - count, count);
    await app.restoreCheckpoint(size, [], payload, new Uint8Array(), "100", snapshot_id, {
      generation: "1", total_rows: String(total), deferred_rows: String(depth - total), scrollback_limit: String(depth),
    });
    const find_prefix = id ? { id, rows: join } : undefined;
    if (!await app.syncHistory({ snapshot_id, rows, find_prefix }) || live().buffer.normal.baseY !== count) {
      throw Error("Failed to install history");
    }
  };
  const capture = async () => {
    await wait(120);
    const { width, height } = live().element!.querySelector(".xterm-screen")!.getBoundingClientRect();
    await new Promise<void>(resolve => {
      bridge.captured = resolve;
      report("pixels", { width, height });
    });
  };
  let sequence = 100;
  const write = async (text: string) => {
    const data = encoder.encode(text);
    const before = sequence;
    sequence += data.length;
    await app.write(data, String(sequence), String(before), "raw");
  };

  await install(tail);
  if (scenario === "near") {
    // Start one line from the edge of the real 72-row Find result page.
    app.find({ term: tag(hit) });
    if (!findId) throw Error("Expected native Find request");
    await install(tail, findId);
    const deadline = clock() + 5000;
    while (!app["terminalFind"].saved?.visible) {
      if (clock() > deadline) throw Error("Missing Find page");
      await frame();
    }
    app.clearFind();
    app.scrollOutput("PageUp");
    if (app["terminalFind"].saved?.top !== 1235 - join) throw Error("Wrong Find origin");
  }
  await wait(150);
  requests = rows = 0;
  report("start");
  const start = clock();
  if (scenario === "near") {
    if (reader === "full") {
      app.scrollOutput("ArrowUp");
      if (!pane.historyWindow.expanding) throw Error("Expected a full history request");
      await install(depth);
      if (live().buffer.normal.viewportY !== 1234) throw Error("Lost Find position");
    } else {
      // The prototypes continue reading from the immutable fixture after
      // closing Find. The application currently releases this lease on close.
      app["terminalFind"].leavePage();
    }
  } else if (reader === "full") {
    pane.historyWindow.read(tail, 0, height, true);
    await install(depth);
  } else if (scenario === "stream" || scenario === "verify") {
    // A frozen viewport leaves space for incoming lines during review.
    live().scrollLines(-1);
  }

  const pages = new Pages(pane.container, live(), reader, read, prefetch);
  const times: number[] = [], edges: number[] = [];
  let previous: number | undefined, first_ms = 0, trimmed = 0;
  async function show(top: number) {
    const before = clock();
    await pages.show(top - trimmed);
    if (scenario === "stream") {
      await Promise.all([frame(), write("\r\nprogress")]);
      if (reader === "full") ++trimmed;
    } else await frame();
    const grid = pages.element;
    if (!grid.lastElementChild!.getBoundingClientRect().height || getComputedStyle(grid).visibility !== "visible") {
      throw Error("Hidden viewport");
    }
    if (scenario !== "verify") {
      for (const i of [0, height - 1]) {
        const text = grid.children[i].textContent!.replace(/\u00a0/g, " ");
        if (!text.startsWith(tag(top + i))) throw Error("Wrong row at " + (top + i) + ": " + text);
      }
    }
    const ms = clock() - before;
    if (previous === undefined) first_ms = clock() - start;
    else {
      times.push(ms);
      if (Math.floor(previous / stride) !== Math.floor(top / stride)) edges.push(ms);
    }
    previous = top;
  }

  try {
    let selection;
    if (scenario === "verify") {
      selection = await verify(pages, show, capture, write);
    } else {
      for (const top of positions()) await show(top);
    }
    await pages.finishRead();
    const elapsed_ms = clock() - start;
    if (scenario === "stream" || scenario === "verify") {
      await write("\x1b[6n");
      const buffer = live().buffer.normal;
      if (replies.length !== 1 || replies[0] !== "\x1b[24;9R" ||
        buffer.getLine(buffer.baseY + height - 1)?.translateToString(true) !== "progress") {
        throw Error("Live PTY did not advance independently");
      }
    }
    if (pending.size) throw Error("Outstanding read");
    if (scenario === "walk" && reader !== "full" && rows !== join + 2 * height) throw Error("Duplicate reads");
    const p95 = (values: number[]) => values.sort((a, b) => a - b)[Math.ceil(values.length * 0.95) - 1];
    const xterm_rows = reader === "full" ? depth : pages.rendered;
    report("done", { prefetch, font, elapsed_ms, first_ms, p95_ms: p95(times), edge_p95_ms: p95(edges),
      max_ms: Math.max(...times), frames: times.length + 1, requests, rows, xterm_rows, ...selection });
  } finally {
    await pages.dispose();
    app.dispose();
  }
}

void run().catch(error => report("error", { message: String(error), stack: error.stack }));
