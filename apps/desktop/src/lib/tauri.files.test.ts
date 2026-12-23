// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FileRequest } from "./types";

const api = vi.hoisted(() => ({ invoke: vi.fn(), destroy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: api.invoke, Channel: class {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ destroy: api.destroy }) }));

const request: FileRequest = { request_id: "request-1", target: { kind: "local" }, operation: { kind: "metadata", path: "/work/file", cwd: null } };

beforeEach(() => { vi.resetModules(); vi.clearAllMocks(); });

describe("file request bridge", () => {
  it("sends local HTML as a path with its pane context through a dedicated command", async () => {
    api.invoke.mockResolvedValueOnce(undefined);
    const { openLocalHtml } = await import("./tauri");
    const file = { target: request.target, path: "report #1.html", cwd: "/work" };
    await openLocalHtml({ ...file, line: null, column: null });
    expect(api.invoke).toHaveBeenCalledExactlyOnceWith("open_local_html", file);
  });

  it("downloads the original file by path and returns the actual saved path", async () => {
    const saved = "Downloads/report (1).bin";
    api.invoke.mockResolvedValueOnce("document-token").mockResolvedValueOnce(saved);
    const { downloadFile } = await import("./tauri");
    const file = { target: request.target, path: "report.bin", cwd: "/work", filename: null };
    const preview = { ...file, content: "preview only", truncated: true, line: 5 };
    await expect(downloadFile(preview)).resolves.toBe(saved);
    expect(api.invoke).toHaveBeenCalledWith("download_file", {
      request: { ...file, destination: "downloads", document_id: "document-token", request_id: expect.any(String) },
      on_progress: expect.anything(),
    });
  });

  it("lets the native picker choose a folder and reports dismissal without a saved file", async () => {
    api.invoke.mockResolvedValueOnce("document-token").mockResolvedValueOnce(null);
    const { downloadFile } = await import("./tauri");
    const file = { target: request.target, path: "image.png", cwd: "/work", filename: null };
    const on_progress = vi.fn();
    await expect(downloadFile(file, undefined, { destination: "choose_folder", on_progress })).resolves.toBeNull();
    expect(api.invoke).toHaveBeenCalledWith("download_file", {
      request: { ...file, destination: "choose_folder", document_id: "document-token", request_id: expect.any(String) },
      on_progress: expect.anything(),
    });
    expect(on_progress).not.toHaveBeenCalled();
  });

  it("rejects unavailable SSH downloads before invoking native commands", async () => {
    const { downloadFile } = await import("./tauri");
    const target = { kind: "ssh", destination: "test-host", unavailable: "Disconnected" } as const;
    await expect(downloadFile({ target, path: "/work/file", cwd: null, filename: null })).rejects.toThrow("Disconnected");
    expect(api.invoke).not.toHaveBeenCalled();
  });

  it("isolates progress and cancellation for two SSH downloads of the same file", async () => {
    let finish!: (path: string) => void;
    let finish_second!: (path: string) => void;
    api.invoke.mockResolvedValueOnce("document-token")
      .mockReturnValueOnce(new Promise<string>((resolve) => { finish = resolve; }))
      .mockReturnValueOnce(new Promise<string>((resolve) => { finish_second = resolve; }))
      .mockResolvedValueOnce(undefined);
    const { downloadFile } = await import("./tauri");
    const target = { kind: "ssh", destination: "test-host" } as const;
    const file = { target, path: "/work/resolved.png", cwd: null, filename: "image.png" };
    const controller = new AbortController();
    const first = vi.fn();
    const second = vi.fn();
    const pending = downloadFile(file, controller.signal, { destination: "downloads", on_progress: first });
    const other = downloadFile(file, undefined, { destination: "choose_folder", on_progress: second });
    await vi.waitFor(() => expect(api.invoke).toHaveBeenCalledTimes(3));
    const { request: { document_id, request_id }, on_progress: first_channel } = api.invoke.mock.calls[1][1];
    const { request: other_request, on_progress: second_channel } = api.invoke.mock.calls[2][1];
    expect(other_request.request_id).not.toBe(request_id);
    expect(other_request.document_id).toBe(document_id);
    const partial = { bytes_written: 4096, total_bytes: 8192 };
    const complete = { bytes_written: 8192, total_bytes: 8192 };
    first_channel.onmessage(partial);
    expect(second).not.toHaveBeenCalled();
    controller.abort();
    expect(api.invoke).toHaveBeenLastCalledWith("cancel_file_request", { request: { document_id, request_id } });
    first_channel.onmessage(complete);
    second_channel.onmessage(complete);
    expect(first).toHaveBeenCalledExactlyOnceWith(partial);
    finish_second("Chosen/image.png");
    await expect(other).resolves.toBe("Chosen/image.png");
    second_channel.onmessage(partial);
    expect(second).toHaveBeenCalledExactlyOnceWith(complete);
    finish("Downloads/image (1).png");
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  });

  it("binds the browser action to the resolved SSH file and visible source", async () => {
    api.invoke.mockResolvedValueOnce("document-token").mockResolvedValueOnce(undefined);
    const { openSshHtml } = await import("./tauri");
    const target = { kind: "ssh", destination: "test-host" } as const;
    const path = "/work/report #1.htm";
    const snapshot = { path, content: "<p>Report</p>", truncated: false };
    const controller = new AbortController();
    await openSshHtml(target, snapshot, controller.signal);
    controller.abort();
    expect(api.invoke).toHaveBeenCalledWith("open_ssh_html", { request: {
      target, path, source: snapshot.content, truncated: false, document_id: "document-token", request_id: expect.any(String),
    } });
    await expect(openSshHtml({ ...target, unavailable: "Disconnected" }, snapshot)).rejects.toThrow("Disconnected");
    expect(api.invoke.mock.calls.map(([command]) => command)).toEqual(["file_document", "open_ssh_html"]);
  });

  it("cancels only the pending SSH HTML transfer and uses a fresh identity on retry", async () => {
    let finish!: () => void;
    api.invoke.mockResolvedValueOnce("document-token")
      .mockReturnValueOnce(new Promise<void>((resolve) => { finish = resolve; }))
      .mockResolvedValueOnce(undefined).mockResolvedValueOnce(undefined);
    const { openSshHtml } = await import("./tauri");
    const target = { kind: "ssh", destination: "test-host" } as const;
    const snapshot = { path: "/work/report.html", content: "<p>Report</p>", truncated: true };
    const controller = new AbortController();
    const pending = openSshHtml(target, snapshot, controller.signal);
    await vi.waitFor(() => expect(api.invoke).toHaveBeenCalledWith("open_ssh_html", expect.anything()));
    const { document_id, request_id } = api.invoke.mock.calls[1][1].request;
    expect(document_id).toBe("document-token");
    expect(request_id).toBeTruthy();
    controller.abort();
    expect(api.invoke).toHaveBeenCalledWith("cancel_file_request", { request: { document_id, request_id } });
    finish();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
    await openSshHtml(target, snapshot);
    expect(api.invoke.mock.calls.map(([command]) => command)).toEqual(["file_document", "open_ssh_html", "cancel_file_request", "open_ssh_html"]);
    const retry = api.invoke.mock.calls[3][1].request;
    expect(retry.document_id).toBe(document_id);
    expect(retry.request_id).not.toBe(request_id);
    expect(retry.truncated).toBe(true);
  });

  it("shares the current document token while each request keeps an independent identity", async () => {
    api.invoke.mockImplementation(async (command: string) => command === "file_document" ? "document-token" : { kind: "metadata", path: "/work/file", entry: null });
    const { fileRequest } = await import("./tauri");
    await Promise.all([fileRequest(request), fileRequest({ ...request, request_id: "request-2" })]);
    expect(api.invoke.mock.calls.filter(([command]) => command === "file_document")).toHaveLength(1);
    expect(api.invoke).toHaveBeenCalledWith("file_request", { request: { ...request, document_id: "document-token" } });
    expect(api.invoke).toHaveBeenCalledWith("file_request", { request: { ...request, request_id: "request-2", document_id: "document-token" } });
  });

  it("cancels only its own request and ignores a response arriving after cancellation", async () => {
    let finish: (value: unknown) => void = () => {};
    api.invoke.mockImplementation((command: string) => command === "file_request" ? new Promise((resolve) => { finish = resolve; }) : Promise.resolve(command === "file_document" ? "document-token" : undefined));
    const { fileRequest } = await import("./tauri");
    const controller = new AbortController();
    const pending = fileRequest(request, controller.signal);
    await vi.waitFor(() => expect(api.invoke).toHaveBeenCalledWith("file_request", expect.anything()));
    controller.abort();
    expect(api.invoke).toHaveBeenCalledWith("cancel_file_request", { request: { request_id: "request-1", document_id: "document-token" } });
    finish({ kind: "metadata", path: "/work/file", entry: null });
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  });

  it("does not start a file operation cancelled while its document token loads", async () => {
    let finish: (value: string) => void = () => {};
    api.invoke.mockReturnValue(new Promise<string>((resolve) => { finish = resolve; }));
    const { fileRequest } = await import("./tauri");
    const controller = new AbortController();
    const pending = fileRequest(request, controller.signal);
    controller.abort();
    finish("document-token");
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
    expect(api.invoke.mock.calls.map(([command]) => command)).toEqual(["file_document"]);
  });
});
