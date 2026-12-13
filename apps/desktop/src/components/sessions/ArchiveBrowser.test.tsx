// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ArchiveBrowser } from "./ArchiveBrowser";
import type { ArchiveResponse, SessionArchive } from "../../lib/types";
const mocks = vi.hoisted(() => ({ request: vi.fn() }));
vi.mock("../../lib/tauri", () => ({ sessionArchive: mocks.request }));
function retainedArchive(lines: string[]): SessionArchive {
  return { session_id: "root", host_key: "local", name: "retained shell", archived_at_ms: 1, expires_at_ms: 0, terminals: [{ terminal_id: "pane", reason: "Closed", lines }] };
}
beforeEach(() => { HTMLDialogElement.prototype.showModal = function () { this.setAttribute("open", ""); }; });
afterEach(() => { cleanup(); vi.clearAllMocks(); });
it("reads local retained output even without any configured or reachable hosts", async () => {
  mocks.request.mockResolvedValue({ kind: "list", archives: [{ session_id: "root", host_key: "removed-host", name: "old shell", archived_at_ms: 1000, expires_at_ms: 604801000, terminals: [{ terminal_id: "pane", reason: "Exited (code 7)", lines: ["previous output", "final output"] }] }] });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /old shell/ }));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("previous output\nfinal output");
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
  expect(screen.getByText(/Stored on this device/)).toBeTruthy();
});

const neighbor = { ...retainedArchive(["other output"]), name: "other shell" };

it("pages through variable-height archive cards without opening them or taking keys from the filter", async () => {
  const archives = [0, 1, 2, 3].map((index) => ({ ...retainedArchive([]), session_id: String(index) }));
  mocks.request.mockResolvedValueOnce({ kind: "list", archives });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  const filter = await screen.findByRole("searchbox");
  const user = userEvent.setup();
  expect(fireEvent.keyDown(filter, { key: "PageDown" })).toBe(true);
  const list = screen.getByRole("navigation");
  list.getBoundingClientRect = () => new DOMRect(0, 0, 200, 200);
  const cards = within(list).getAllByRole("button");
  const tops = [0, 72, 174, 246];
  cards.forEach((card, index) => {
    card.getBoundingClientRect = () => new DOMRect(0, tops[index] - list.scrollTop, 200, 72);
  });
  cards[0].focus();
  await user.keyboard("{PageDown}");
  expect(document.activeElement).toBe(cards[2]);
  await user.keyboard("{PageUp}");
  expect(document.activeElement).toBe(cards[0]);
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
});

async function filterArchives() {
  const release = { ...retainedArchive([]), name: "Release logs", host_key: "host:ci", archived_at_ms: Date.UTC(2025, 4, 8) };
  const others = Array.from({ length: 4 }, (_, index) => ({ ...retainedArchive(["hidden text"]), session_id: String(index) }));
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [release, ...others] })
    .mockResolvedValueOnce({ kind: "output", lines: ["preview"], next_offset: null, history_gap: false });
  const on_close = vi.fn();
  render(<ArchiveBrowser targets={[{ kind: "ssh", host_id: "ci", host_name: "Build machine", destination: "ci" }]} on_close={on_close} />);
  const filter = await screen.findByRole<HTMLInputElement>("searchbox");
  const user = userEvent.setup();
  await user.type(filter, "2025 BUILD release{ArrowDown}");
  const cards = document.querySelectorAll(".archive-card-select");
  expect(cards).toHaveLength(1);
  expect(document.activeElement).toBe(cards[0]);
  expect(Array.from(cards[0].querySelectorAll("mark"), (mark) => mark.textContent)).toEqual(["Release", "Build", "2025"]);
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
  await user.keyboard("{Enter}");
  expect(await screen.findByText("preview")).toBeTruthy();
  return { filter, on_close, user };
}

it("filters archive metadata, preserving a matching preview and clearing a hidden deletion target", async () => {
  const { filter, on_close, user } = await filterArchives();
  fireEvent.change(filter, { target: { value: "Build" } });
  expect(screen.getByText("preview")).toBeTruthy();
  const confirm = () => fireEvent.click(screen.getByRole("button", { name: "Delete archive" }));
  confirm();
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("button", { name: "Delete permanently" })).toBeNull();
  expect(filter.value).toBe("Build");
  confirm();
  fireEvent.change(filter, { target: { value: "hidden text" } });
  expect(screen.getByText("No matching archives.")).toBeTruthy();
  expect(screen.queryByText("preview")).toBeNull();
  expect(screen.queryByRole("button", { name: /Delete/ })).toBeNull();
  await user.click(filter);
  expect(fireEvent.keyDown(filter, { key: "Escape" })).toBe(false);
  expect(filter.value).toBe("");
  expect(document.querySelectorAll(".archive-card-select")).toHaveLength(5);
  expect(screen.queryByRole("button", { name: /Delete/ })).toBeNull();
  expect(on_close).not.toHaveBeenCalled();
  expect(mocks.request).toHaveBeenCalledTimes(2);
});

it("locks the filter during deletion and returns focus there after deleting the only match", async () => {
  const { filter } = await filterArchives();
  let finish!: (response: ArchiveResponse) => void;
  mocks.request.mockReturnValueOnce(new Promise<ArchiveResponse>((resolve) => { finish = resolve; }));
  fireEvent.click(screen.getByRole("button", { name: "Delete archive" }));
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  expect(filter.disabled).toBe(true);
  await act(async () => finish({ kind: "deleted" }));
  await waitFor(() => expect(document.activeElement).toBe(filter));
  expect(filter.disabled).toBe(false);
  expect(screen.getByText("No matching archives.")).toBeTruthy();
  fireEvent.change(filter, { target: { value: "" } });
  expect(document.querySelectorAll(".archive-card-select")).toHaveLength(4);
});

async function confirmDeletion(...others: SessionArchive[]) {
  const archive = { ...retainedArchive(["retained output"]), host_key: "removed-host", archived_at_ms: Date.UTC(2025, 3, 2, 12, 34) };
  archive.terminals.push({ terminal_id: "second", reason: "Closed", lines: ["second output"] });
  const on_close = vi.fn();
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [archive, ...others] });
  render(<ArchiveBrowser targets={[]} on_close={on_close} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  fireEvent.click(screen.getByRole("button", { name: "Delete archive" }));
  const cancel = screen.getByRole("button", { name: "Cancel" });
  const group = cancel.closest<HTMLElement>('.archive-confirm[role="group"]')!;
  const remove = within(group).getByRole("button", { name: "Delete permanently" });
  expect(within(group).getAllByRole("button", { description: /retained shell.*removed-host.*2 panes.*cannot be undone/ })).toHaveLength(2);
  expect(screen.getByLabelText("Archived terminal output").tabIndex).toBe(0);
  await waitFor(() => expect(document.activeElement).toBe(cancel));
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
  return { archive, group, remove, on_close };
}

it("identifies the entire archive and restores focus when Escape or Cancel dismisses the prompt", async () => {
  const { archive, group, on_close } = await confirmDeletion();
  for (const detail of [archive.name, archive.host_key, new Date(archive.archived_at_ms).toLocaleString("en"), "2 panes"]) {
    expect(group.textContent).toContain(detail);
  }
  expect(group.textContent).toMatch(/cannot be undone|can[’']t be undone/i);
  const escape = new Event("cancel", { cancelable: true });
  fireEvent(screen.getByRole("dialog"), escape);
  expect(escape.defaultPrevented).toBe(true);
  expect(on_close).not.toHaveBeenCalled();
  const trigger = () => screen.getByRole("button", { name: "Delete archive" });
  await waitFor(() => expect(document.activeElement).toBe(trigger()));
  fireEvent.click(trigger());
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(document.activeElement).toBe(trigger()));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("retained output");
  expect(mocks.request).toHaveBeenCalledOnce();
});

it("cancels confirmation when another archive is selected", async () => {
  await confirmDeletion(neighbor);
  fireEvent.click(screen.getByRole("button", { name: /other shell/ }));
  expect(screen.queryByRole("button", { name: "Delete permanently" })).toBeNull();
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("other output");
  expect(mocks.request).toHaveBeenCalledOnce();
});

it("locks selection during deletion and focuses the neighboring archive without selecting it", async () => {
  const { remove, on_close } = await confirmDeletion(neighbor);
  let finish!: (response: ArchiveResponse) => void;
  mocks.request.mockReturnValueOnce(new Promise<ArchiveResponse>((resolve) => { finish = resolve; }));
  const other = screen.getByRole<HTMLButtonElement>("button", { name: /other shell/ });
  fireEvent.click(remove);
  const deleting = screen.getByRole<HTMLButtonElement>("button", { name: "Deleting…" });
  expect(deleting.disabled).toBe(true);
  expect(screen.getByRole("status").textContent).toBe("Deleting…");
  expect(document.activeElement?.matches(".archive-confirm")).toBe(true);
  expect(fireEvent.keyDown(document.activeElement!, { key: "Escape" })).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }));
  expect(on_close).not.toHaveBeenCalled();
  expect(other.disabled).toBe(true);
  fireEvent.click(other);
  fireEvent.click(deleting);
  expect(mocks.request).toHaveBeenCalledTimes(2);
  expect(mocks.request).toHaveBeenLastCalledWith({ kind: "delete", host_key: "removed-host", session_id: "root" });
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("retained output");
  await act(async () => finish({ kind: "deleted" }));
  await waitFor(() => expect(document.activeElement).toBe(other));
  expect(screen.queryByRole("button", { name: /retained shell/ })).toBeNull();
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("Select an archived session.");
});

it.each(["storage error", "unexpected response"])("allows retry after deletion fails with %s", async (failure) => {
  const { remove } = await confirmDeletion();
  if (failure === "storage error") mocks.request.mockRejectedValueOnce(new Error("Storage unavailable"));
  else mocks.request.mockResolvedValueOnce({ kind: "saved" });
  act(() => remove.focus());
  fireEvent.click(remove);
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toMatch(failure === "storage error" ? /Storage unavailable/ : /unexpected/i);
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" })));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("retained output");
  mocks.request.mockResolvedValueOnce({ kind: "deleted" });
  fireEvent.click(screen.getByRole("button", { name: "Delete permanently" }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Close" })));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.getByText("No retained archives on this device.")).toBeTruthy();
});

it("keeps a late read from another pane out of a retried preview", async () => {
  const archive = retainedArchive([]);
  archive.terminals.push({ terminal_id: "tests", reason: "Closed", lines: [] });
  let finish!: (response: ArchiveResponse) => void;
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [archive] })
    .mockReturnValueOnce(new Promise<ArchiveResponse>((resolve) => { finish = resolve; }))
    .mockRejectedValueOnce(new Error("Read failed"))
    .mockResolvedValueOnce({ kind: "output", lines: ["tests passed"], next_offset: null, history_gap: false });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  fireEvent.click(screen.getByRole("button", { name: /Pane 2/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  expect(await screen.findByText("tests passed")).toBeTruthy();
  await act(async () => finish({ kind: "output", lines: ["old"], next_offset: null, history_gap: true }));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("tests passed");
  expect(screen.queryByText(/Earlier output is unavailable/)).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("shows local storage failures without pretending the inventory is empty", async () => {
  mocks.request.mockRejectedValue(new Error("Storage unavailable"));
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  expect((await screen.findByRole("alert")).textContent).toContain("Storage unavailable");
  expect(screen.queryByText("No retained archives on this device.")).toBeNull();
});

it("loads durable history in pages and appends the final current screen", async () => {
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [{ session_id: "root", host_key: "local", name: "durable", archived_at_ms: 1, expires_at_ms: 0, terminals: [{ terminal_id: "pane", reason: "Closed", lines: [] }] }] })
    .mockResolvedValueOnce({ kind: "output", lines: ["first history"], next_offset: "42", history_gap: false })
    .mockResolvedValueOnce({ kind: "output", lines: ["later history", "current screen"], next_offset: null, history_gap: false });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /durable/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Load more output" }));
  await waitFor(() => expect(screen.getByLabelText("Archived terminal output").textContent).toBe("first history\nlater history\ncurrent screen"));
  expect(mocks.request).toHaveBeenLastCalledWith({ kind: "read", host_key: "local", session_id: "root", terminal_id: "pane", offset: "42" });
  expect(screen.queryByRole("button", { name: "Load more output" })).toBeNull();
});

it("keeps Unicode-indexed styling on the correct line after reading another page", async () => {
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive([])] })
    .mockResolvedValueOnce({ kind: "output", lines: ["earlier"], next_offset: "1", history_gap: false })
    .mockResolvedValueOnce({ kind: "output", lines: ["😀red"], styles: [{
      line: 0, spans: [{ start: 1, length: 3, style: { foreground: { kind: "rgb", red: 220, green: 10, blue: 20 } } }],
    }], next_offset: null, history_gap: false });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Load more output" }));
  const span = await screen.findByText("red");
  expect(span.style.color).toBe("rgb(220, 10, 20)");
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("earlier\n😀red");
});

it("shows a retained-history gap across archive pages and clears it for another archive", async () => {
  const other = { ...retainedArchive(["complete inline output"]), session_id: "other", name: "complete shell" };
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive([]), other] })
    .mockResolvedValueOnce({ kind: "output", lines: ["retained tail"], next_offset: "42", history_gap: true })
    .mockResolvedValueOnce({ kind: "output", lines: ["final screen"], next_offset: null, history_gap: false });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  expect(await screen.findByText(/Earlier output is unavailable/)).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Load more output" }));
  await waitFor(() => expect(screen.getByLabelText("Archived terminal output").textContent).toBe("retained tail\nfinal screen"));
  expect(screen.getByText(/Earlier output is unavailable/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /complete shell/ }));
  expect(screen.queryByText(/Earlier output is unavailable/)).toBeNull();
});

it("shows a retained-history gap for inline archived output", async () => {
  const archive = retainedArchive(["retained output"]);
  archive.terminals[0].history_gap = true;
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [archive] });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  expect(screen.getByText(/Earlier output is unavailable/)).toBeTruthy();
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("retained output");
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
});

it.each([{ lines: [""] }, { lines: ["", " \t", ""] }])("shows an empty message for inline output with only whitespace: $lines", async ({ lines }) => {
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive(lines)] });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("No readable retained output is available.");
  expect(mocks.request).toHaveBeenCalledExactlyOnceWith({ kind: "list" });
});

it("preserves blank lines and spaces around readable inline output", async () => {
  const lines = ["", " \t", "  retained output  ", "", " "];
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive(lines)] });
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe(lines.join("\n"));
});

it("shows loading until a blank-only durable read has completed", async () => {
  let resolve_read!: (response: ArchiveResponse) => void;
  const pending_read = new Promise<ArchiveResponse>((resolve) => { resolve_read = resolve; });
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive([])] })
    .mockReturnValueOnce(pending_read);
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("Loading retained output…");
  await act(async () => { resolve_read({ kind: "output", lines: ["", " \t", ""], next_offset: null, history_gap: false }); });
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("No readable retained output is available.");
  expect(screen.queryByRole("button", { name: "Load more output" })).toBeNull();
});

it.each([
  { final_lines: ["retained output", ""], expected: "\n \t\n\nretained output\n" },
  { final_lines: ["", " \t"], expected: "No readable retained output is available." },
])("distinguishes blank loaded pages from a completed archive: $final_lines", async ({ final_lines, expected }) => {
  let resolve_read!: (response: ArchiveResponse) => void;
  const pending_read = new Promise<ArchiveResponse>((resolve) => { resolve_read = resolve; });
  mocks.request.mockResolvedValueOnce({ kind: "list", archives: [retainedArchive([])] })
    .mockResolvedValueOnce({ kind: "output", lines: ["", " \t", ""], next_offset: "42", history_gap: false })
    .mockReturnValueOnce(pending_read);
  render(<ArchiveBrowser targets={[]} on_close={vi.fn()} />);
  fireEvent.click(await screen.findByRole("button", { name: /retained shell/ }));
  const load_more = await screen.findByRole("button", { name: "Load more output" });
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("No readable text in the loaded output.");
  fireEvent.click(load_more);
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe("Loading retained output…");
  expect(screen.getByRole("button", { name: "Loading…" }).hasAttribute("disabled")).toBe(true);
  await act(async () => { resolve_read({ kind: "output", lines: final_lines, next_offset: null, history_gap: false }); });
  expect(screen.getByLabelText("Archived terminal output").textContent).toBe(expected);
  expect(screen.queryByRole("button", { name: "Load more output" })).toBeNull();
});
