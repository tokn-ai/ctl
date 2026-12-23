// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FilePreviewRequest, PreviewSnapshot } from "../../lib/types";
import { LocaleProvider } from "../i18n/LocaleContext";
import { LocalizedError } from "../i18n/messages";
import { FilePreviewProvider, PreviewPanel, PreviewWindowPage, useFilePreview } from "./FilePreview";
import { parseFileLink } from "./fileLinks";
import type { HighlightRequest, HighlightResult } from "./highlight";

const api = vi.hoisted(() => ({
  openPreviewWindow: vi.fn(), closePreviewWindow: vi.fn(), openExternalUrl: vi.fn(), downloadFile: vi.fn(),
  openLocalHtml: vi.fn(), openSshHtml: vi.fn(), loadPreviewWindow: vi.fn(), loadFilePreview: vi.fn(),
}));
const syntax = vi.hoisted(() => ({ terminate: vi.fn(), request: vi.fn() }));
vi.mock("../../lib/tauri", () => ({ ...api, setNativeWindowTitle: vi.fn() }));
vi.mock("./previewModel", () => ({ loadFilePreview: api.loadFilePreview }));
vi.mock("./highlight.worker?worker&inline", async () => {
  const { highlightCode } = await import("./highlight");
  return { default: class {
    onmessage?: (event: { data: HighlightResult }) => void;
    postMessage(request: HighlightRequest) {
      syntax.request(request);
      queueMicrotask(() => this.onmessage?.({ data: highlightCode(request) }));
    }
    terminate() { syntax.terminate(); this.onmessage = undefined; }
  } };
});

const snapshot: PreviewSnapshot = { target: { kind: "local" }, path: "/work/readme.md", title: "readme.md", line: null,
  column: null, content: "# Read me", kind: "markdown", scroll_top: 0, truncated: false };
const request: FilePreviewRequest = { target: { kind: "local" }, path: "readme.md", cwd: "/work", line: null, column: null };

beforeEach(() => { vi.clearAllMocks(); api.openPreviewWindow.mockResolvedValue("preview-id"); api.openExternalUrl.mockResolvedValue(undefined); api.closePreviewWindow.mockResolvedValue(undefined); });
afterEach(() => { cleanup(); localStorage.removeItem("ctmux.desktop.language"); vi.restoreAllMocks(); });

function Actions({ first = request }: { first?: FilePreviewRequest }) {
  const previews = useFilePreview()!;
  return <><button onClick={() => previews.open(first)}>First</button><button onClick={() => previews.open({ ...request, path: "other.md" })}>Second</button></>;
}

describe("file preview", () => {
  it.each([false, true])("downloads the original image from its context menu and toolbar (dedicated=%s)", async (dedicated) => {
    const image = { ...snapshot, kind: "image" as const, title: "photo.jpg", path: "/store/content", content: "data:image/jpeg;base64,YQ==" };
    api.downloadFile.mockResolvedValueOnce("Downloads/photo.jpg").mockResolvedValueOnce("Downloads/photo (1).jpg");
    render(<PreviewPanel snapshot={image} dedicated={dedicated} error={null} on_retry={() => {}} />);
    const img = screen.getByRole("img");
    expect(fireEvent.contextMenu(img, { clientX: 100, clientY: 90 })).toBe(false);
    fireEvent.click(screen.getByRole("menuitem", { name: "Download image" }));
    await screen.findByText("Saved to Downloads/photo.jpg");
    expect(screen.queryByRole("menu")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    await screen.findByText("Saved to Downloads/photo (1).jpg");
    expect(api.downloadFile).toHaveBeenCalledTimes(2);
    for (const [source, , options] of api.downloadFile.mock.calls) {
      expect(source).toEqual({ target: image.target, path: image.path, cwd: null, filename: image.title });
      expect(options.destination).toBe("downloads");
    }
    fireEvent.error(img);
    expect(screen.getByRole("alert").textContent).toMatch(/could not be displayed/);
    expect(screen.getByRole("button", { name: "Download" })).toHaveProperty("disabled", false);
  });

  it.each(["files.binary", "files.image_too_large", "files.unsupported_encoding"])("offers the original SSH file after %s", async (reason) => {
    const target = { kind: "ssh", destination: "test-host" } as const;
    const first = { ...request, path: "assets/archive.bin", target };
    api.loadFilePreview.mockRejectedValueOnce(new LocalizedError(reason));
    api.downloadFile.mockRejectedValueOnce(new Error("Disk full")).mockResolvedValueOnce("Downloads/archive.bin");
    render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    const button = await screen.findByRole("button", { name: "Download" });
    fireEvent.click(button);
    await screen.findByText("Disk full");
    expect(api.downloadFile).toHaveBeenCalledExactlyOnceWith({ target, path: first.path, cwd: first.cwd, filename: null },
      expect.any(AbortSignal), { destination: "downloads", on_progress: expect.any(Function) });
    fireEvent.click(button);
    await screen.findByText("Saved to Downloads/archive.bin");
    expect(screen.queryByText("Disk full")).toBeNull();
    expect(api.loadFilePreview).toHaveBeenCalledTimes(1);
  });

  it("offers a one-time folder choice for unpreviewable SSH files and handles dismissal", async () => {
    const target = { kind: "ssh", destination: "test-host" } as const;
    const first = { ...request, target, path: "archive.bin" };
    api.loadFilePreview.mockRejectedValueOnce(new LocalizedError("files.binary"));
    api.downloadFile.mockResolvedValueOnce(null).mockResolvedValueOnce("Downloads/archive.bin");
    render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    const options = await screen.findByRole("button", { name: "Download options" });
    fireEvent.keyDown(options, { key: "ArrowUp" });
    const choose = screen.getByRole("menuitem", { name: "Choose folder…" });
    expect(document.activeElement).toBe(choose);
    fireEvent.keyDown(choose, { key: "Escape" });
    expect(document.activeElement).toBe(options);
    expect(api.downloadFile).not.toHaveBeenCalled();
    fireEvent.click(options);
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Choose folder…" })));
    expect(api.downloadFile).toHaveBeenCalledExactlyOnceWith({ target, path: first.path, cwd: first.cwd, filename: null },
      expect.any(AbortSignal), { destination: "choose_folder", on_progress: expect.any(Function) });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.queryByText(/Saved to/)).toBeNull();
    expect(screen.getByRole("alert").textContent).toContain("Binary files");
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    await screen.findByText("Saved to Downloads/archive.bin");
    expect(api.downloadFile.mock.calls[1][2].destination).toBe("downloads");
  });

  it("reports bytes actually saved in a chosen folder from the image context menu", async () => {
    let finish!: (path: string) => void;
    api.downloadFile.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
    const image = { ...snapshot, kind: "image" as const, title: "photo.jpg", content: "data:image/jpeg;base64,YQ==" };
    render(<PreviewPanel snapshot={image} dedicated error={null} on_retry={() => {}} />);
    fireEvent.contextMenu(screen.getByRole("img"));
    fireEvent.click(screen.getByRole("menuitem", { name: "Choose folder…" }));
    const options = api.downloadFile.mock.calls[0][2];
    expect(options.destination).toBe("choose_folder");
    const bar = screen.getByRole("progressbar", { name: "Download progress" });
    expect(bar.hasAttribute("value")).toBe(false);
    const mib = 1024 * 1024;
    act(() => options.on_progress({ bytes_written: mib, total_bytes: 4 * mib }));
    expect(bar).toHaveProperty("value", mib);
    expect(bar).toHaveProperty("max", 4 * mib);
    expect(bar.getAttribute("aria-valuetext")).toBe("1 MiB / 4 MiB · 25%");
    expect(screen.getByRole("button", { name: "Download options" })).toHaveProperty("disabled", true);
    await act(async () => finish("Pictures/photo.jpg"));
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.getByText("Saved to Pictures/photo.jpg")).toBeTruthy();
  });

  it.each(["files.missing", "files.directory", "files.not_regular"])("skips downloads for %s", async (reason) => {
    api.loadFilePreview.mockRejectedValueOnce(new LocalizedError(reason));
    render(<FilePreviewProvider><Actions /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    await screen.findByRole("alert");
    expect(screen.queryByRole("button", { name: "Download" })).toBeNull();
  });

  it("cancels a full Markdown download on request and when replacing the preview", async () => {
    api.loadFilePreview.mockResolvedValueOnce({ snapshot: { ...snapshot, truncated: true }, truncated: true })
      .mockResolvedValueOnce({ snapshot: { ...snapshot, title: "other.md", path: "/work/other.md" }, truncated: false });
    let finish!: (path: string) => void;
    api.downloadFile.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }))
      .mockReturnValueOnce(new Promise(() => {}));
    render(<FilePreviewProvider><Actions /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    const button = await screen.findByRole("button", { name: "Download" });
    fireEvent.click(button);
    expect(screen.getByRole("button", { name: "Downloading…" })).toHaveProperty("disabled", true);
    expect(screen.getByRole("button", { name: "Open window" })).toHaveProperty("disabled", true);
    expect(api.downloadFile).toHaveBeenCalledExactlyOnceWith({ target: snapshot.target, path: snapshot.path, cwd: null, filename: snapshot.title },
      expect.any(AbortSignal), { destination: "downloads", on_progress: expect.any(Function) });
    const { on_progress } = api.downloadFile.mock.calls[0][2];
    act(() => on_progress({ bytes_written: 4194304, total_bytes: 8388608 }));
    expect(screen.getByText("4 MiB / 8 MiB · 50%")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(api.downloadFile.mock.calls[0][1].aborted).toBe(true);
    await act(async () => finish("cancelled.md"));
    expect(screen.queryByText(/Saved to/)).toBeNull();
    fireEvent.click(button);
    act(() => on_progress({ bytes_written: 8388608, total_bytes: 8388608 }));
    expect(screen.getByRole("progressbar").hasAttribute("value")).toBe(false);
    fireEvent.click(screen.getByText("Second"));
    await screen.findByText("other.md");
    expect(api.downloadFile.mock.calls[1][1].aborted).toBe(true);
  });

  it.each(["report.html", "docs/intro.HTM", "file:///work/a%20b.HtMl"])("hands %s to the browser without loading a preview", (link) => {
    const first = { ...request, ...parseFileLink(link)! };
    render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    expect(api.openLocalHtml).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("First"));
    expect(api.openLocalHtml).toHaveBeenCalledExactlyOnceWith(first);
    expect(api.openExternalUrl).not.toHaveBeenCalled();
    expect(api.loadFilePreview).not.toHaveBeenCalled();
    expect(api.openPreviewWindow).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each([
    ["report.html#L2", "local"],
    ["report.htm:2:4", "local"],
    ["file://other-host/work/report.html", "local"],
    ["report.html", "ssh"],
    ["report.htm#L2", "ssh"],
    ["file://other-host/work/report.html", "ssh"],
  ])("shows only numbered source for %s on %s", async (link, host) => {
    const first: FilePreviewRequest = { ...request, ...parseFileLink(link)!,
      target: host === "ssh" ? { kind: "ssh", destination: "test-host" } : request.target };
    const content = '<script src="app.js"></script>\n<iframe src="other.html"></iframe>\n<img src="pixel.png">\n<link rel="stylesheet" href="app.css">';
    const source = { ...snapshot, ...first, kind: "text", title: first.path.split("/").pop(), content };
    api.loadFilePreview.mockResolvedValueOnce({ snapshot: source, truncated: false });
    const view = render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    await waitFor(() => expect(view.container.querySelector("code .hljs-name")).toBeTruthy());
    expect(api.loadFilePreview).toHaveBeenCalledExactlyOnceWith(first, expect.any(AbortSignal));
    expect(view.container.querySelector("code")?.textContent).toBe(content);
    expect(view.container.querySelector(".file-preview-gutter")?.textContent).toBe("1\n2\n3\n4");
    if (first.line) expect(view.container.querySelector("mark")?.textContent).toBe(content.split("\n")[1]);
    expect(view.container.querySelector("iframe,object,embed,script,img,link")).toBeNull();
    expect(api.openLocalHtml).not.toHaveBeenCalled();
    expect(api.openSshHtml).not.toHaveBeenCalled();
    expect(!!screen.queryByRole("button", { name: "Open in browser" })).toBe(host === "ssh");
    expect(api.openExternalUrl).not.toHaveBeenCalled();
  });

  it("opens SSH HTML only on request and keeps the selected source line through errors and retries", async () => {
    const target = { kind: "ssh", destination: "test-host" } as const;
    const first = { ...request, ...parseFileLink("report.htm:2:4")!, target };
    const path = "/work/build/report.HTML";
    const source = { ...snapshot, target, path, title: "report.htm", kind: "text", line: 2, column: 4,
      content: '<!doctype html>\n<script src="app.js"></script>' };
    api.loadFilePreview.mockResolvedValueOnce({ snapshot: source, truncated: false });
    let reject!: (error: Error) => void;
    api.openSshHtml.mockReturnValueOnce(new Promise<void>((_, fail) => { reject = fail; })).mockResolvedValueOnce(undefined);
    const view = render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    const button = await screen.findByRole("button", { name: "Open in browser", description: /run scripts and load web assets from this SSH folder/i });
    expect(api.openSshHtml).not.toHaveBeenCalled();
    fireEvent.click(button);
    expect(button).toHaveProperty("disabled", true);
    expect(button.textContent).toBe("Opening…");
    fireEvent.click(button);
    expect(api.openSshHtml).toHaveBeenCalledExactlyOnceWith(target, source, expect.any(AbortSignal));
    await act(async () => reject(new Error("Browser unavailable")));
    expect(screen.getByRole("alert").textContent).toBe("Browser unavailable");
    expect(button).toHaveProperty("disabled", false);
    await act(async () => { fireEvent.click(button); });
    expect(api.openSshHtml).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(view.container.querySelector("mark")?.textContent).toBe('<script src="app.js"></script>');
    expect(view.container.querySelector("script,iframe,a")).toBeNull();
    expect(api.openLocalHtml).not.toHaveBeenCalled();
    expect(api.openExternalUrl).not.toHaveBeenCalled();
  });

  it("shows the native SSH read error unchanged and lets the user retry opening the full HTML file", async () => {
    const source: PreviewSnapshot = { ...snapshot, target: { kind: "ssh", destination: "test-host" },
      path: "/work/report.html", title: "report.html", kind: "text", content: "<p>Report</p>", truncated: true };
    const failure = { code: "permission_denied", message: "Permission denied reading report.html at byte 1048576." };
    api.loadPreviewWindow.mockResolvedValueOnce(source);
    api.openSshHtml.mockRejectedValueOnce(failure).mockResolvedValueOnce(undefined);
    const view = render(<PreviewWindowPage />);
    const button = await screen.findByRole("button", { name: "Open in browser" });
    fireEvent.click(button);
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", failure.message);
    expect(view.container.querySelector("code")?.textContent).toBe(source.content);
    expect(button).toHaveProperty("disabled", false);
    await act(async () => { fireEvent.click(button); });
    expect(api.openSshHtml).toHaveBeenCalledTimes(2);
    expect(api.openSshHtml).toHaveBeenLastCalledWith(source.target, source, expect.any(AbortSignal));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain("first 1 MiB");
  });

  it("cancels the SSH browser transfer when the floating preview closes", async () => {
    const first: FilePreviewRequest = { ...request, target: { kind: "ssh", destination: "test-host" }, path: "report.html" };
    const source = { ...snapshot, target: first.target, path: "/work/report.html", title: first.path, kind: "text" };
    api.loadFilePreview.mockResolvedValueOnce({ snapshot: source, truncated: false });
    api.openSshHtml.mockReturnValueOnce(new Promise(() => {}));
    render(<FilePreviewProvider><Actions first={first} /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    fireEvent.click(await screen.findByRole("button", { name: "Open in browser" }));
    const signal = api.openSshHtml.mock.calls[0][2];
    expect(signal.aborted).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Close file preview" }));
    expect(signal.aborted).toBe(true);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("ignores an aborted SSH transfer's late failure while a replacement is opening", async () => {
    const source: PreviewSnapshot = { ...snapshot, target: { kind: "ssh", destination: "test-host" },
      path: "/work/report.html", title: "report.html", kind: "text" };
    let reject!: (error: Error) => void;
    api.openSshHtml.mockReturnValueOnce(new Promise<void>((_, fail) => { reject = fail; }))
      .mockReturnValueOnce(new Promise(() => {}));
    const preview = (file: PreviewSnapshot) => <PreviewPanel dedicated snapshot={file} error={null} on_retry={() => {}} />;
    const view = render(preview(source));
    fireEvent.click(screen.getByRole("button", { name: "Open in browser" }));
    view.rerender(preview({ ...source, path: "/work/other.html", title: "other.html" }));
    expect(api.openSshHtml.mock.calls[0][2].aborted).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Open in browser" }));
    await act(async () => reject(new Error("Earlier transfer failed")));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("button", { name: "Opening…" })).toHaveProperty("disabled", true);
    const signal = api.openSshHtml.mock.calls[1][2];
    expect(signal.aborted).toBe(false);
    fireEvent.keyDown(screen.getByRole("region"), { key: "w", code: "KeyW", ctrlKey: true });
    expect(signal.aborted).toBe(true);
    expect(api.closePreviewWindow).toHaveBeenCalledOnce();
  });

  it("offers the same explicit SSH browser action in a dedicated window", async () => {
    localStorage.setItem("ctmux.desktop.language", "zh-Hans");
    const target = { kind: "ssh", destination: "test-host" };
    const path = "/work/report.htm";
    const source = { ...snapshot, target, path, title: "report.htm", kind: "text", content: "<p>Report</p>", truncated: true };
    api.loadPreviewWindow.mockResolvedValueOnce(source);
    api.openSshHtml.mockResolvedValueOnce(undefined);
    render(<LocaleProvider><PreviewWindowPage /></LocaleProvider>);
    const button = await screen.findByRole("button", { name: "在浏览器中打开", description: /运行脚本/ });
    expect(api.openSshHtml).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(button); });
    expect(api.openSshHtml).toHaveBeenCalledExactlyOnceWith(target, source, expect.any(AbortSignal));
    expect(screen.getByText(/完整文件/)).toBeTruthy();
    expect(api.loadFilePreview).not.toHaveBeenCalled();
    expect(api.closePreviewWindow).not.toHaveBeenCalled();
  });

  it.each([
    ["report.html", "/work/report.txt"],
    ["report.txt", "/work/report.html"],
    ["report.xhtml", "/work/report.xhtml"],
  ])("requires HTML extensions on both SSH file name %s and resolved path %s", (title, path) => {
    render(<PreviewPanel snapshot={{ ...snapshot, target: { kind: "ssh", destination: "test-host" },
      kind: "text", path, title }} error={null} on_retry={() => {}} />);
    expect(screen.queryByRole("button", { name: "Open in browser" })).toBeNull();
  });

  it("keeps a dedicated Markdown preview open when launching relative HTML and reports failures inline", async () => {
    api.loadPreviewWindow.mockResolvedValueOnce({ ...snapshot, content: "[Report](docs/a%20b.html)" });
    api.openLocalHtml.mockRejectedValueOnce(new Error("Browser unavailable")).mockResolvedValueOnce(undefined);
    render(<PreviewWindowPage />);
    const link = await screen.findByRole("link", { name: "Report" });
    expect(link.getAttribute("href")).toBe("#");
    expect(api.openLocalHtml).not.toHaveBeenCalled();
    await act(async () => { fireEvent.click(link); });
    expect(api.openLocalHtml).toHaveBeenCalledExactlyOnceWith({ ...request, path: "docs/a b.html" });
    expect(screen.getByRole("alert")).toHaveProperty("textContent", "Browser unavailable");
    fireEvent.click(link);
    expect(api.openLocalHtml).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByRole("link", { name: "Report" })).toBe(link);
    expect(api.loadFilePreview).not.toHaveBeenCalled();
  });

  it("ignores a delayed browser failure after a successful retry", async () => {
    let reject!: (error: Error) => void;
    api.loadPreviewWindow.mockResolvedValueOnce({ ...snapshot, content: "[Report](report.html)" });
    api.openLocalHtml.mockReturnValueOnce(new Promise<void>((_, fail) => { reject = fail; })).mockResolvedValueOnce(undefined);
    render(<PreviewWindowPage />);
    const link = await screen.findByRole("link", { name: "Report" });
    fireEvent.click(link);
    fireEvent.click(link);
    await act(async () => reject(new Error("Earlier attempt failed")));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(api.openLocalHtml).toHaveBeenCalledTimes(2);
  });

  it.each(["C:\\", "\\\\?\\C:\\"])("resolves relative HTML from Markdown at a Windows drive root %s", async (cwd) => {
    api.loadPreviewWindow.mockResolvedValueOnce({ ...snapshot, path: cwd + "readme.md", content: "[Report](report.html)" });
    render(<PreviewWindowPage />);
    fireEvent.click(await screen.findByRole("link", { name: "Report" }));
    expect(api.openLocalHtml).toHaveBeenCalledExactlyOnceWith({ ...request, cwd, path: "report.html" });
  });

  it("finishes the originating gesture's focus handoff while a remote file is loading", () => {
    let next_frame: FrameRequestCallback = () => {};
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => { next_frame = callback; return 1; });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
    api.loadFilePreview.mockReturnValue(new Promise(() => {}));
    const terminal_key = vi.fn();
    const view = render(<FilePreviewProvider><textarea aria-label="Terminal" onKeyDown={terminal_key} /><Actions /></FilePreviewProvider>);
    const terminal = screen.getByRole("textbox", { name: "Terminal" });
    terminal.focus();
    fireEvent.click(screen.getByText("First"));
    const content = view.container.querySelector<HTMLDivElement>(".file-preview-content")!;
    expect(document.activeElement).toBe(content);
    terminal.focus(); // A trailing native mouse/key gesture can restore xterm.
    act(() => next_frame(0));
    expect(document.activeElement).toBe(content);
    expect(screen.getByRole("status").textContent).toContain("Loading");
    fireEvent.keyDown(content, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(api.loadFilePreview.mock.calls[0][1].aborted).toBe(true);
    expect(terminal_key).not.toHaveBeenCalled();
  });

  it("keeps deliberate terminal focus during the initial nonmodal handoff", () => {
    let next_frame: FrameRequestCallback = () => {};
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) => { next_frame = callback; return 1; });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});
    api.loadFilePreview.mockReturnValue(new Promise(() => {}));
    render(<FilePreviewProvider><textarea aria-label="Terminal" /><Actions /></FilePreviewProvider>);
    const terminal = screen.getByRole("textbox", { name: "Terminal" });
    terminal.focus();
    fireEvent.click(screen.getByText("First"));
    fireEvent.pointerDown(terminal);
    terminal.focus();
    act(() => next_frame(0));
    expect(document.activeElement).toBe(terminal);
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("focuses the nonmodal preview and restores its source focus when Escape closes it", async () => {
    api.loadFilePreview.mockResolvedValue({ snapshot, truncated: false });
    const view = render(<FilePreviewProvider><Actions /></FilePreviewProvider>);
    const source = screen.getByText("First");
    source.focus();
    fireEvent.click(source);
    await screen.findByRole("heading", { name: "Read me" });
    const content = view.container.querySelector<HTMLDivElement>(".file-preview-content")!;
    expect(document.activeElement).toBe(content);
    expect(screen.getByRole("dialog").getAttribute("aria-modal")).toBe("false");
    fireEvent.keyDown(content, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(source);
  });

  it("opens a dedicated window from its snapshot without fetching the file again", async () => {
    api.loadPreviewWindow.mockResolvedValue({ ...snapshot, scroll_top: 240, truncated: true });
    const view = render(<PreviewWindowPage />);
    await screen.findByRole("heading", { name: "Read me" });
    const content = view.container.querySelector<HTMLDivElement>(".file-preview-content")!;
    await waitFor(() => expect(content.scrollTop).toBe(240));
    expect(api.loadPreviewWindow).toHaveBeenCalledOnce();
    expect(api.loadFilePreview).not.toHaveBeenCalled();
    expect(screen.getByRole("status").textContent).toContain("first 1 MiB");
    fireEvent.keyDown(screen.getByRole("region"), { key: "w", code: "KeyW", ctrlKey: true });
    expect(api.closePreviewWindow).toHaveBeenCalledOnce();
  });

  it("restores dedicated image scrolling after decoding without overriding later user scrolling", () => {
    let decoded = false;
    let scroll_top = 0;
    vi.spyOn(Element.prototype, "scrollTop", "set").mockImplementation(function (this: Element, value: number) {
      if (this.classList.contains("file-preview-content")) scroll_top = decoded ? value : 0;
    });
    const view = render(<PreviewPanel dedicated snapshot={{ ...snapshot, kind: "image", content: "data:image/png;base64,aW1hZ2U=", scroll_top: 240 }} error={null} on_retry={() => {}} />);
    const content = view.container.querySelector<HTMLDivElement>(".file-preview-content")!;
    expect(scroll_top).toBe(0);
    decoded = true;
    fireEvent.load(screen.getByRole("img"));
    expect(scroll_top).toBe(240);
    content.scrollTop = 120;
    fireEvent.load(screen.getByRole("img"));
    expect(scroll_top).toBe(120);
  });

  it("cancels replaced requests and ignores a late response from the previous file", async () => {
    let first: (value: unknown) => void = () => {};
    api.loadFilePreview.mockImplementationOnce(() => new Promise((resolve) => { first = resolve; }))
      .mockResolvedValueOnce({ snapshot: { ...snapshot, title: "other.md", content: "# Current" }, truncated: false });
    render(<FilePreviewProvider><Actions /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    expect(screen.getByRole("status").textContent).toContain("Loading");
    fireEvent.click(screen.getByText("Second"));
    await screen.findByRole("heading", { name: "Current" });
    expect(api.loadFilePreview.mock.calls[0][1].aborted).toBe(true);
    first({ snapshot, truncated: false });
    await Promise.resolve();
    expect(screen.queryByRole("heading", { name: "Read me" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close file preview" }));
    expect(api.loadFilePreview.mock.calls[1][1].aborted).toBe(true);
  });

  it("moves the content and scroll position into a dedicated window", async () => {
    api.loadFilePreview.mockResolvedValue({ snapshot, truncated: false });
    const view = render(<FilePreviewProvider><Actions /></FilePreviewProvider>);
    fireEvent.click(screen.getByText("First"));
    await screen.findByRole("heading", { name: "Read me" });
    view.container.querySelector<HTMLDivElement>(".file-preview-content")!.scrollTop = 240;
    fireEvent.click(screen.getByRole("button", { name: "Open window" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(api.openPreviewWindow).toHaveBeenCalledExactlyOnceWith({ ...snapshot, scroll_top: 240 }, "readme.md — Preview");
  });

  it("passes the chosen language to the native title and preserves the file name and contents", async () => {
    localStorage.setItem("ctmux.desktop.language", "zh-Hans");
    api.loadFilePreview.mockResolvedValue({ snapshot, truncated: false });
    render(<LocaleProvider><FilePreviewProvider><Actions /></FilePreviewProvider></LocaleProvider>);
    fireEvent.click(screen.getByText("First"));
    await screen.findByRole("heading", { name: "Read me" });
    fireEvent.click(screen.getByRole("button", { name: "打开窗口" }));
    await waitFor(() => expect(api.openPreviewWindow).toHaveBeenCalledExactlyOnceWith(snapshot, "readme.md — 预览"));
  });

  it("scrolls to line 10 and highlights Rust using the visible filename, including for symlinks", async () => {
    const content = "\n".repeat(9) + 'fn main() { println!("<script>"); }\n';
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return { top: this.matches("mark") ? 310 : 110 } as DOMRect;
    });
    const view = render(<PreviewPanel snapshot={{ ...snapshot, title: "main.rs", path: "/store/content",
      kind: "text", content, line: 10 }} error={null} on_retry={() => {}} />);
    const container = view.container.querySelector(".file-preview-content")!;
    expect(screen.getByText("main.rs:10")).toBeTruthy();
    expect(container.scrollTop).toBe(152);
    const gutter = container.querySelector(".file-preview-gutter")!;
    expect(gutter.getAttribute("aria-hidden")).toBe("true");
    expect(gutter.textContent).toBe("1\n2\n3\n4\n5\n6\n7\n8\n9\n10");
    expect(gutter.querySelector(".file-preview-line-number")?.textContent).toBe("10");
    expect(container.querySelector("mark")?.textContent).toBe(content.trim());
    container.scrollTop = 80;
    await waitFor(() => expect(container.querySelector("mark .hljs-keyword")?.textContent).toBe("fn"));
    expect(container.querySelector("code")?.textContent).toBe(content);
    expect(container.querySelector("script")).toBeNull();
    expect(container.scrollTop).toBe(80);
  });

  it("preserves multiline syntax, blank lines and CRLF around the marker", async () => {
    const content = "/* start\r\n  body\r\n\r\nend */\r\n";
    const preview = (line: number) => <PreviewPanel snapshot={{ ...snapshot, kind: "text", title: "test.ts",
      content, line }} error={null} on_retry={() => {}} />;
    const view = render(preview(2));
    const code = view.container.querySelector("code")!;
    expect(view.container.querySelector(".file-preview-gutter")?.textContent).toBe("1\n2\n3\n4");
    await waitFor(() => expect(code.querySelector("mark .hljs-comment")?.textContent).toBe("  body"));
    expect(code.textContent).toBe(content);
    view.rerender(preview(3));
    expect(view.container.querySelector(".file-preview-line-number")?.textContent).toBe("3");
    expect(code.querySelector("mark")?.textContent).toBe("");
    expect(code.textContent).toBe(content);
    view.rerender(preview(5));
    expect(view.container.querySelector(".file-preview-line-number")?.textContent).toBe("5");
    expect(code.querySelector("mark")?.textContent).toBe("");
    view.rerender(preview(20));
    expect(view.container.querySelector(".file-preview-line-number")).toBeNull();
    expect(code.querySelector("mark")).toBeNull();
    expect(code.textContent).toBe(content);
  });

  it("numbers plain text with no linked line and skips the gutter for an empty file", () => {
    const preview = (content: string) => <PreviewPanel snapshot={{ ...snapshot, kind: "text", title: "notes.txt",
      content }} error={null} on_retry={() => {}} />;
    const view = render(preview("start\n\nfinish"));
    expect(view.container.querySelector(".file-preview-gutter")?.textContent).toBe("1\n2\n3");
    expect(view.container.querySelector(".file-preview-code")?.textContent).toBe("start\n\nfinish");
    view.rerender(preview(""));
    expect(view.container.querySelector(".file-preview-gutter")).toBeNull();
  });

  it("keeps the gutter bounded while scrolling through a newline-heavy file", () => {
    const content = "\n".repeat(99_999) + "last";
    const view = render(<PreviewPanel dedicated snapshot={{ ...snapshot, kind: "text", title: "output.log",
      content, line: 100_000 }} error={null} on_retry={() => {}} />);
    const scroll = view.container.querySelector(".file-preview-content")!;
    const gutter = scroll.querySelector(".file-preview-gutter")!;
    expect(gutter.textContent?.split("\n").length).toBeLessThan(1000);
    expect(gutter.textContent?.startsWith("1\n2\n")).toBe(true);
    fireEvent.scroll(scroll, { target: { scrollTop: 99_980 * 20 } });
    expect(gutter.textContent?.endsWith("99999\n100000")).toBe(true);
    expect(gutter.querySelector(".file-preview-line-number")?.textContent).toBe("100000");
    expect(scroll.querySelector("code")?.textContent).toBe(content);
    fireEvent.scroll(scroll, { target: { scrollTop: 0 } });
    expect(gutter.textContent?.startsWith("1\n2\n")).toBe(true);
  });

  it("keeps a large file's line visible without sending it to the highlighter", () => {
    const content = "a".repeat(300_000) + "\nconst value = 1;";
    const view = render(<PreviewPanel snapshot={{ ...snapshot, kind: "text", title: "example.js",
      content, line: 2 }} error={null} on_retry={() => {}} />);
    expect(view.container.querySelector("mark")?.textContent).toBe("const value = 1;");
    expect(view.container.querySelector("code")?.textContent).toBe(content);
    expect(syntax.request).not.toHaveBeenCalled();
  });

  it("follows a Markdown heading link and carries its line into source and a dedicated window", async () => {
    const href = "docs/engine.md#one-game-and-several-ui-clients";
    const heading = "## One game and several **UI** clients";
    const engine = { ...snapshot, title: "engine.md", path: "/work/docs/engine.md",
      content: ["# Engine", "", "Intro", "", heading, "", "Details."].join("\n") };
    api.loadPreviewWindow.mockResolvedValueOnce({ ...snapshot, content: `[Engine](${href})` });
    api.loadFilePreview.mockResolvedValueOnce({ snapshot: engine, truncated: false });
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      return { top: this.matches("h2") ? 510 : 110 } as DOMRect;
    });
    const view = render(<PreviewWindowPage />);
    fireEvent.click(await screen.findByRole("link", { name: "Engine" }));
    const result = await screen.findByRole("heading", { name: "One game and several UI clients" });
    expect(api.loadFilePreview).toHaveBeenCalledExactlyOnceWith({ ...request, path: "docs/engine.md",
      anchor: "one-game-and-several-ui-clients" }, expect.any(AbortSignal));
    expect(result.classList.contains("file-preview-target")).toBe(true);
    expect(result.closest(".file-preview-content")?.scrollTop).toBe(352);
    expect(api.openLocalHtml).not.toHaveBeenCalled();
    expect(api.openExternalUrl).not.toHaveBeenCalled();
    const panel = within(screen.getByRole("dialog"));
    fireEvent.click(panel.getByRole("button", { name: "Source" }));
    expect(view.container.querySelector("mark")?.textContent).toBe(heading);
    expect(view.container.querySelector(".file-preview-line-number")?.textContent).toBe("5");
    fireEvent.click(panel.getByRole("button", { name: "Rendered" }));
    fireEvent.click(panel.getByRole("button", { name: "Open window" }));
    await waitFor(() => expect(api.openPreviewWindow).toHaveBeenCalledExactlyOnceWith(
      { ...engine, line: 5, scroll_top: expect.any(Number) }, "engine.md — Preview"));
    view.unmount();
    const dedicated = render(<PreviewPanel dedicated snapshot={api.openPreviewWindow.mock.calls[0][0]} error={null} on_retry={() => {}} />);
    expect(dedicated.container.querySelector("h2.file-preview-target")?.textContent).toBe("One game and several UI clients");
  });

  it("jumps within the same document to duplicate and encoded headings without reopening the file", () => {
    const content = ["[Again](#setup-1) [Guide](#%E6%8C%87%E5%8D%97) [Missing](#absent)", "",
      "## Setup!", "", "> ## Setup", "", "指南", "---"].join("\n");
    const view = render(<PreviewPanel dedicated snapshot={{ ...snapshot, content, line: 1 }} error={null} on_retry={() => {}} />);
    fireEvent.click(screen.getByRole("link", { name: "Again" }));
    expect(view.container.querySelector("blockquote h2.file-preview-target")?.textContent).toBe("Setup");
    expect(view.container.querySelectorAll(".file-preview-target")).toHaveLength(1);
    fireEvent.click(screen.getByRole("link", { name: "Missing" }));
    expect(screen.getByRole("alert").textContent).toContain("#absent");
    expect(view.container.querySelector(".file-preview-target")).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Guide" }));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(view.container.querySelector("h2.file-preview-target")?.textContent).toBe("指南");
    fireEvent.click(screen.getByRole("button", { name: "Source" }));
    expect(view.container.querySelector(".file-preview-line-number")?.textContent).toBe("7");
    expect(api.loadFilePreview).not.toHaveBeenCalled();
    expect(api.openExternalUrl).not.toHaveBeenCalled();
  });

  it("keeps encoded footnote destinations scoped to the rendered preview", () => {
    const content = "Details[^指南].\n\n[^指南]: More details.";
    const view = render(<PreviewPanel snapshot={{ ...snapshot, content }} error={null} on_retry={() => {}} />);
    const destination = view.container.querySelector<HTMLElement>("li[id]")!;
    destination.scrollIntoView = vi.fn();
    fireEvent.click(view.container.querySelector("sup a")!);
    expect(destination.scrollIntoView).toHaveBeenCalledOnce();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("renders the addressed Markdown block and preserves the source toggle in a separate window", async () => {
    const linked = { ...snapshot, content: "# Guide\n\n- First\n- **Second**\n  - Nested", line: 4 };
    const promote = vi.fn();
    const view = render(<PreviewPanel snapshot={linked} error={null} on_retry={() => {}} on_promote={promote} />);
    expect(screen.getByRole("heading", { name: "Guide" })).toBeTruthy();
    expect(view.container.querySelector("li.file-preview-target > strong")?.textContent).toBe("Second");
    fireEvent.click(screen.getByRole("button", { name: "Source" }));
    expect(view.container.querySelector("mark")?.textContent).toBe("- **Second**");
    expect(view.container.querySelector(".file-preview-line-number")?.textContent).toBe("4");
    fireEvent.click(screen.getByRole("button", { name: "Open window" }));
    await waitFor(() => expect(promote).toHaveBeenCalledExactlyOnceWith({ ...linked, kind: "text" }));
    view.unmount();
    const dedicated = render(<PreviewPanel dedicated snapshot={promote.mock.calls[0][0]} error={null} on_retry={() => {}} />);
    expect(dedicated.container.querySelector("mark")?.textContent).toBe("- **Second**");
    expect(dedicated.container.querySelector(".file-preview-line-number")?.textContent).toBe("4");
    fireEvent.click(screen.getByRole("button", { name: "Rendered" }));
    expect(dedicated.container.querySelector(".file-preview-gutter")).toBeNull();
    expect(screen.getByRole("heading", { name: "Guide" })).toBeTruthy();
    expect(dedicated.container.querySelector("li.file-preview-target > strong")?.textContent).toBe("Second");
  });

  it("renders Markdown tables, tasks and highlighted fences while leaving unknown code as text", async () => {
    const content = [
      "|File|Language|", "|---|---|", "|main.rs|Rust|", "", "- [x] Ready", "",
      "```rust", "fn main() {}", "```", "", "```unknown", "<img src=x>", "```",
    ].join("\n");
    const view = render(<PreviewPanel snapshot={{ ...snapshot, content }} error={null} on_retry={() => {}} />);
    expect(screen.getByRole("cell", { name: "Rust" })).toBeTruthy();
    expect(screen.getByRole("checkbox", { checked: true })).toHaveProperty("disabled", true);
    await waitFor(() => expect(view.container.querySelector("pre code .hljs-keyword")?.textContent).toBe("fn"));
    expect(view.container.querySelector(".file-preview-gutter")).toBeNull();
    expect(screen.getByText("<img src=x>").tagName).toBe("CODE");
    expect(view.container.querySelector("img")).toBeNull();
    expect(syntax.request).toHaveBeenCalledTimes(2);
    expect(syntax.terminate).toHaveBeenCalledOnce();
  });

  it.each([
    ["src/main.rs#L10", "src/main.rs"],
    ["src/main.rs:10", "src/main.rs"],
    ["src/版本%201.rs#L10", "src/版本 1.rs"],
  ])("opens %s relative to the current Markdown file", (link, path) => {
    const open_file = vi.fn();
    render(<PreviewPanel snapshot={{ ...snapshot, content: `[Source](${link})` }} error={null} on_retry={() => {}} on_open_file={open_file} />);
    fireEvent.click(screen.getByRole("link", { name: "Source" }));
    expect(open_file).toHaveBeenCalledExactlyOnceWith({ target: snapshot.target, cwd: "/work", path, line: 10, column: null });
    expect(api.openExternalUrl).not.toHaveBeenCalled();
  });

  it("renders Markdown without running HTML or loading referenced images", async () => {
    render(<PreviewPanel snapshot={{ ...snapshot, content: '# Hello\n<script>alert(1)</script>\n\n![tracking](https://example.com/pixel.png)\n\n[Docs](https://example.com/docs)' }} error={null} on_retry={() => {}} />);
    expect(screen.getByRole("heading", { name: "Hello" })).toBeTruthy();
    expect(document.querySelector("script")).toBeNull();
    expect(document.querySelector("img")).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Docs" }));
    expect(api.openExternalUrl).toHaveBeenCalledExactlyOnceWith("https://example.com/docs");
  });

  it("keeps local Markdown destinations out of DOM navigation and rejects unsafe schemes", () => {
    const open_file = vi.fn();
    render(<PreviewPanel snapshot={{ ...snapshot, content: '[Source](file:///work/main.rs:12)\n\n[Script](javascript:alert%281%29)\n\n[Whitespace](java&#x0a;script:alert%281%29)\n\n[Data](data:text/html,hello)\n\n[Other](blob:https://example.com/id)' }} error={null} on_retry={() => {}} on_open_file={open_file} />);
    const source = screen.getByRole("link", { name: "Source" });
    expect(source.getAttribute("href")).toBe("#");
    fireEvent.click(source);
    expect(open_file).toHaveBeenCalledExactlyOnceWith({ target: snapshot.target, cwd: "/work", path: "/work/main.rs", line: 12, column: null });
    for (const name of ["Script", "Whitespace", "Data", "Other"]) expect(screen.getByText(name).getAttribute("href"), name).toBeNull();
    expect(api.openExternalUrl).not.toHaveBeenCalled();
  });

  it("preserves failed promotion content and shows its error", async () => {
    const promote = vi.fn().mockRejectedValue(new Error("Window limit reached"));
    render(<PreviewPanel snapshot={snapshot} error={null} on_retry={() => {}} on_promote={promote} />);
    fireEvent.click(screen.getByRole("button", { name: "Open window" }));
    expect(await screen.findByRole("alert")).toHaveProperty("textContent", "Window limit reached");
    expect(screen.getByRole("heading", { name: "Read me" })).toBeTruthy();
  });
});
