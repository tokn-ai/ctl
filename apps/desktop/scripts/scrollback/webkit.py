"""One offscreen WebKitGTK trial. Only the WebProcess contributes CPU and RSS."""
import hashlib
import json
import os
from pathlib import Path
import sys
import time

import gi

gi.require_version("Gtk", "3.0")
gi.require_version("WebKit2", "4.1")
from gi.repository import GLib, Gtk, WebKit2

root, scenario, reader = sys.argv[1:]
root = Path(root)
delay = int(os.getenv("READ_DELAY_MS", "0"))
if not 0 <= delay <= 1000:
    raise ValueError("READ_DELAY_MS must be between 0 and 1000")
font = int(os.getenv("TEXT_SIZE", "13"))
if not 8 <= font <= 20:
    raise ValueError("Choose a TEXT_SIZE between 8 and 20 to fit the fixture window")


def row(i):
    def span(start, length, index=None, **style):
        if index is not None:
            style["foreground"] = dict(kind="indexed", index=index)
        return dict(start=start, length=length, style={k: v for k, v in style.items() if v})

    text = f"build {i:05} {'crate compilation step completed':<48}"
    styles = [span(0, len(text), 2)]
    width, wrapped = 80, False
    if scenario == "dense":
        styles = [span(k * 4, 3, (k + 2) % 16, bold=bool(k % 2), italic=bool(k % 3),
                       underline=bool(k % 5)) for k in range(15)]
    if scenario == "verify":
        # The wrap crosses the first 384-row page boundary.
        j = i % 512
        if j == 383:
            text, styles, wrapped = " " * 78 + "br", [], True
        elif j == 384:
            text, styles = f"idge {i:05}", []
        elif j == 385:
            text, width = f"界面 wide café e\u0301 箱 {i:05}", 78
            styles = [span(0, 2, 5, underline=True), span(3, 4, 4, bold=True)]
        elif j == 386:
            text = "red italic dim bold inverse underline strike rgb"
            styles = [span(0, 3, 1), span(4, 6, italic=True), span(11, 3, faint=True),
                      span(15, 4, bold=True), span(20, 7, inverse=True), span(28, 9, underline=True),
                      span(38, 6, strikethrough=True), span(45, 3,
                          foreground=dict(kind="rgb", red=19, green=210, blue=109),
                          background=dict(kind="indexed", index=53)),
                      span(49, 3, background=dict(kind="indexed", index=4))]
        elif j == 387:
            text, styles = "https://example.org/file ./sample.rs:15 literal <input> &amp;", []
        elif j in (388, 389):
            text, styles = "duplicate prompt", []
        elif j == 390:
            text, styles = "UTF-16 𝄞 → 🙂 ok", []
    return json.dumps(dict(text=text.ljust(width), wrapped=wrapped, styles=styles),
                      ensure_ascii=False, separators=(",", ":"))


def web_process():
    stack = [Path("/proc/self")]
    while stack:
        path = stack.pop()
        try:
            if (path / "comm").read_text().startswith("WebKitWebProces"):
                return path / "stat"
            for children in path.glob("task/*/children"):
                stack.extend(Path("/proc", pid) for pid in children.read_text().split())
        except FileNotFoundError:
            continue
    raise RuntimeError("WebKit web process not found")


def sample():
    global cpu, peak, resident
    stat = process.read_text().split()
    cpu = round((int(stat[13]) + int(stat[14])) * 1000 / os.sysconf("SC_CLK_TCK"))
    resident = int(stat[23]) * os.sysconf("SC_PAGE_SIZE")
    peak = max(peak, resident)
    return True


lines = [row(i) for i in range(10_000)]
window = Gtk.OffscreenWindow()
window.set_default_size(max(1100, 60 * font), max(620, 36 * font))
view = WebKit2.WebView.new_with_context(WebKit2.WebContext.new_ephemeral())
window.add(view)
window.show_all()
process, sampler, peak, size, status = None, None, 0, 0, 1
checks = hashlib.sha256()


def fail(message):
    print(message, file=sys.stderr)
    Gtk.main_quit()
    return False


def evaluate(script):
    view.evaluate_javascript(script, -1, None, None, None, None, None)


def receive(_manager, result):
    global process, sampler, first_cpu, initial, size, status
    message = json.loads(result.get_js_value().to_string())
    event = message.pop("event")
    if event == "read":
        first, count = message["first"], message["count"]
        if not 0 <= first < first + count <= len(lines):
            return fail(message)
        data = "[" + ",".join(lines[first:first + count]) + "]"
        size += len(data.encode())
        reply = f"window.receive({message['id']},{json.dumps(data)})"
        if delay:
            GLib.timeout_add(delay, evaluate, reply)
        else:
            evaluate(reply)
    elif event == "start":
        process = web_process()
        sample()
        first_cpu, initial, size = cpu, resident, 0
        sampler = GLib.timeout_add(25, sample)
    elif event == "pixels":
        image = window.get_pixbuf()
        data, stride = image.get_pixels(), image.get_rowstride()
        width = message["width"] * image.get_n_channels()
        if not 0 < width <= stride or not 0 < message["height"] <= image.get_height():
            return fail("Grid outside offscreen window")
        for y in range(message["height"]):
            checks.update(data[y * stride:y * stride + width])
        evaluate("window.captured()")
    elif event == "done":
        sample()
        message.update(bytes=size, delay_ms=delay, cpu_ms=cpu - first_cpu, peak_mib=round(peak / 2**20, 1),
                       growth_mib=round((peak - initial) / 2**20, 1))
        if scenario == "verify":
            copied = message.pop("copied").encode()
            checks.update(copied)
            message.update(check=checks.hexdigest(), copied_bytes=len(copied))
        print(json.dumps(message), flush=True)
        status = 0
        Gtk.main_quit()
    else:
        fail(message)


channel = view.get_user_content_manager()
channel.register_script_message_handler("bench")
channel.connect("script-message-received::bench", receive)
terminated = view.connect("web-process-terminated", lambda *_: fail("Web process exited"))
GLib.timeout_add_seconds(120, lambda: fail("Trial timed out"))
script = (root / "bench.js").read_bytes().decode().replace("</script>", r"<\/script>")
style = (root / "bench.css").read_text()
config = json.dumps(dict(scenario=scenario, reader=reader, font=font, prefetch=os.getenv("PREFETCH") != "0"))
view.load_html(f'<!doctype html><meta charset="utf-8"><style>{style}</style><body>'
               f'<script>window.config={config};'
               'window.onerror=(message,_,line,column)=>webkit.messageHandlers.bench.postMessage('
               'JSON.stringify({event:"error",message,line,column}));'
               'window.onunhandledrejection=e=>window.onerror(String(e.reason));'
               f'</script><script>{script}</script>', None)
try:
    Gtk.main()
finally:
    if sampler:
        GLib.source_remove(sampler)
    view.disconnect(terminated)
    view.terminate_web_process()
    window.destroy()
    for _ in range(300):
        while Gtk.events_pending():
            Gtk.main_iteration_do(False)
        if not process or not process.exists():
            break
        time.sleep(0.01)
    else:
        sys.exit("Web process did not exit")
sys.exit(status)
