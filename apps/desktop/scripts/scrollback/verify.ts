import { Pages, height, width } from "./pages";
import { cellWidth } from "./virtualRows";

// Keep endpoints in snapshot cells while pages turn. Assemble the string only
// at copy time, including missing ranges fetched from the same snapshot.
async function copy(pages: Pages, start: number, end: number) {
  const first = Math.floor(start / width);
  const last = Math.floor((end - 1) / width);
  pages.highlight(start, end);
  const terminal = pages.terminal;
  if (terminal && first >= pages.first && last < pages.first + terminal.buffer.normal.length) {
    return terminal.getSelection();
  }
  const columns = cellWidth(pages.live);
  let cell = first * width;
  let text = "";
  for await (const rows of pages.selection(first, last + 1)) {
    for (const row of rows) {
      if (cell >= start && cell + width <= end) text += row.text;
      else {
        let position = cell, include = false;
        for (const ch of row.text) {
          const n = columns(ch);
          if (n) include = position >= start && position < end;
          if (position < start && position + n > start) text += " ";
          if (include) text += ch;
          position += n;
        }
      }
      cell += width;
      if (cell < end && !row.wrapped) text += "\n";
    }
  }
  return text;
}

// Use WebKit hit testing and unmodified mouse events for the same wrap in
// all three views. The xterm cases exercise xterm's native selection model.
async function drag(pages: Pages, top: number) {
  const rect = pages.element.firstElementChild!.getBoundingClientRect();
  function send(type: string, row: number, column: number) {
    const x = rect.left + column * rect.width / width;
    const y = rect.top + (row + 0.5) * rect.height;
    const target = document.elementFromPoint(x, y);
    const root = pages.terminal?.element ?? pages.element.parentElement;
    if (!target || !root?.contains(target)) throw Error("Selection hit the wrong pane");
    const event = new MouseEvent(type, {
      clientX: x, clientY: y, buttons: type === "mouseup" ? 0 : 1, button: 0,
      detail: 1, bubbles: true, cancelable: true, view: window,
    });
    target.dispatchEvent(event);
    return point(rect, top, event);
  }
  const start = send("mousedown", 7, 78);
  const end = send("mousemove", 8, 4);
  send("mouseup", 8, 4);
  const text = pages.terminal ? pages.terminal.getSelection() : await copy(pages, start, end);
  if (text !== "bridge") throw Error("Incorrect mouse selection " + JSON.stringify(text));
}

function point(rect: DOMRect, top: number, event: MouseEvent) {
  const x = Math.round((event.clientX - rect.left) * width / rect.width);
  const y = Math.floor((event.clientY - rect.top) / rect.height);
  return (top + y) * width + x;
}

export async function verify(
  pages: Pages, show: (top: number) => Promise<void>, capture: () => Promise<void>, write: (text: string) => Promise<void>,
) {
  const top = 376;
  await show(top);
  await capture();
  const expect = async (y: number, x: number, cells: number, expected: string) => {
    const start = y * width + x;
    if (await copy(pages, start, start + cells) !== expected) throw Error("Copy mismatch at " + start);
  };
  await drag(pages, top);
  await expect(383, 78, 6, "bridge");
  await expect(385, 0, 4, "界面");
  await capture();
  await expect(385, 5, 4, "wide");
  await expect(385, 15, 1, "e\u0301");
  await expect(390, 7, 1, "𝄞");
  await expect(388, 0, width + 16, "duplicate prompt".padEnd(width) + "\nduplicate prompt");

  const start = 383 * width + 78;
  const last = 1600;
  for (let current = top + height; current < last - 15; current += height) {
    await show(current);
    pages.highlight(start, (current + height - 1) * width + 7);
  }
  await show(last - 15);
  const end = last * width + 7;
  const before = performance.now();
  const copied = await copy(pages, start, end);
  const copy_ms = Math.round(performance.now() - before);
  if (!copied.startsWith("bridge") || !copied.endsWith("build 0")) throw Error("Invalid selection");
  await show(top);
  await expect(383, 78, 6, "bridge");
  await write("\r\nprogress".repeat(40));
  await capture();
  if (!pages.element.children[8].textContent?.startsWith("idge 00384")) throw Error("Review position moved");
  if (pages.terminal && pages.terminal.getSelection() !== "bridge") throw Error("Lost selection");
  if (!pages.terminal && await copy(pages, start, start + 6) !== "bridge") throw Error("Stale snapshot");
  return { copied, copy_ms };
}
