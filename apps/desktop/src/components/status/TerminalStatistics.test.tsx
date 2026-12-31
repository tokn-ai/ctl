// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SessionSummary } from "../../lib/types";
import { TerminalStatisticsProvider } from "../../features/statistics/TerminalStatisticsContext";
import { TerminalStatisticsStore } from "../../features/statistics/TerminalStatisticsStore";
import { TerminalStatistics } from "./TerminalStatistics";

afterEach(cleanup);

const session: SessionSummary = { target: { kind: "local" }, session_id: "session", terminal_id: "pane", name: "shell", status: "running",
  next_sequence: "0", terminal_size: { columns: 80, rows: 24, pixel_width: null, pixel_height: null } };

describe("terminal statistics status", () => {
  it("follows the footer tab order and leaves Escape alone after focus moves outside", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    const store = new TerminalStatisticsStore();
    const snapshot = vi.spyOn(store, "snapshot");
    const history_bytes = vi.fn(() => 100);
    store.update(Symbol(), { session, phase: "attached", attachment_id: "connection", history_bytes });
    render(<TerminalStatisticsProvider store={store}>
      <TerminalStatistics session={session} on_resume={resume} />
      <button>Next</button>
    </TerminalStatisticsProvider>);
    const trigger = screen.getByRole("button", { name: "Terminal statistics" });
    const next = screen.getByText("Next");
    act(() => store.tick());
    expect(snapshot).not.toHaveBeenCalled();
    expect(history_bytes).not.toHaveBeenCalled();
    await user.click(trigger);
    const panel = screen.getByRole("group", { name: "Terminal statistics" });
    expect(document.activeElement).toBe(panel);
    expect(trigger.getAttribute("aria-controls")).toBe(panel.id);
    expect(snapshot).toHaveBeenCalledWith(session);
    expect(history_bytes).toHaveBeenCalled();
    await user.tab();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "How these are measured" }));
    await user.tab();
    expect(document.activeElement).toBe(next);
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    snapshot.mockClear();
    history_bytes.mockClear();
    act(() => store.tick());
    await user.keyboard("{Escape}");
    expect(document.activeElement).toBe(next);
    expect(resume).not.toHaveBeenCalled();
    expect(snapshot).not.toHaveBeenCalled();
    expect(history_bytes).not.toHaveBeenCalled();
  });

  it("distinguishes keyboard and pointer visits and closes when a dialog takes over", async () => {
    const user = userEvent.setup();
    const resume = vi.fn();
    const controls = (inert: boolean) => <TerminalStatisticsProvider>
      <TerminalStatistics session={session} inert={inert} on_resume={resume} />
    </TerminalStatisticsProvider>;
    const { rerender } = render(controls(false));
    const trigger = screen.getByRole("button", { name: "Terminal statistics" });
    trigger.focus();
    await user.keyboard("{Enter}{Escape}");
    expect(document.activeElement).toBe(trigger);
    expect(resume).not.toHaveBeenCalled();
    await user.click(trigger);
    await user.keyboard("{Escape}");
    expect(resume).toHaveBeenCalledOnce();
    await user.click(trigger);
    rerender(controls(true));
    expect(trigger.matches(":disabled")).toBe(true);
    expect(screen.queryByRole("group")).toBeNull();
    rerender(controls(false));
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(resume).toHaveBeenCalledOnce();
  });

  it("shows just the window totals and rates when there is no selected terminal", async () => {
    const user = userEvent.setup();
    render(<TerminalStatisticsProvider><TerminalStatistics session={null} /></TerminalStatisticsProvider>);
    await user.click(screen.getByRole("button", { name: "Terminal statistics" }));
    expect(screen.getByRole("table", { name: "All tabs" })).toBeTruthy();
    expect(screen.queryByText("Selected session")).toBeNull();
    expect(screen.queryByText("Pending events")).toBeNull();
    expect(screen.queryByText(/retained history/)).toBeNull();
  });

  it("shows an unavailable retention reading without requiring the user to expand the notes", () => {
    render(<TerminalStatisticsProvider><TerminalStatistics session={session} /></TerminalStatisticsProvider>);
    fireEvent.click(screen.getByRole("button", { name: "Terminal statistics" }));
    expect(screen.getByText(/hasn’t reported retained history/).closest("[hidden]")).toBeNull();
  });

  it("keeps complete details accessible and updates history/rates without new terminal events", () => {
    let now = 0;
    const store = new TerminalStatisticsStore(() => now);
    const id = Symbol();
    const source = { session, phase: "attached" as const, attachment_id: "connection", history_bytes: () => 1024 };
    store.update(id, source);
    store.received({ event_type: "advance", kind: "raw", attachment_id: "connection", event_id: "1",
      sequence_start: "0", sequence_end: "1", data_base64: "eA==" });
    store.sample(id, { event_type: "attachment_statistics", attachment_id: "connection", uploaded_bytes: "100", downloaded_bytes: "200",
      round_trip_ms: 12, event_lag_ms: 30, pending_events: 1, history_session_id: "session", history_retained_bytes: "2048" });
    now = 500;
    store.tick();
    render(<TerminalStatisticsProvider store={store}><TerminalStatistics session={session} /></TerminalStatisticsProvider>);
    expect(screen.queryByText("History 1 KiB / 2 KiB")).toBeNull();
    const summary = screen.getByLabelText("Terminal statistics");
    fireEvent.click(summary);
    expect(summary.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("1 KiB / 2 KiB")).toBeTruthy();
    const details = screen.getByRole("region", { name: "Terminal statistics details" });
    expect(document.activeElement?.contains(details)).toBe(true);
    const table = within(screen.getByRole("table", { name: "All tabs" }));
    expect(table.getByRole("row", { name: "Download 400 B/s 200 B" })).toBeTruthy();
    expect(table.getByRole("row", { name: "Upload 200 B/s 100 B" })).toBeTruthy();
    expect(table.getByRole("row", { name: "Events received 2/s 1" })).toBeTruthy();
    expect(screen.getByText("shell · local")).toBeTruthy();
    const notes = screen.getByRole("button", { name: "How these are measured" });
    const explanation = screen.getByText(/unread output still waiting upstream/);
    expect(explanation.closest("[hidden]")).toBeTruthy();
    fireEvent.click(notes);
    expect(explanation.closest("[hidden]")).toBeNull();
    act(() => { now = 1000; store.tick(); });
    expect(notes.getAttribute("aria-expanded")).toBe("true");
    expect(table.getByRole("row", { name: "Events received 0/s 1" })).toBeTruthy();
    expect(table.getByRole("row", { name: "Download 0 B/s 200 B" })).toBeTruthy();
    fireEvent.click(notes);
    act(() => { store.update(id, { ...source, phase: "disconnected" }); store.tick(); });
    expect(screen.getByText(/last measured before disconnect/).closest("[hidden]")).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(summary.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(summary);
    fireEvent.click(summary);
    fireEvent.pointerDown(document.body);
    expect(summary.getAttribute("aria-expanded")).toBe("false");
  });
});
