import { describe, expect, it } from "vitest";
import type { AttachmentViewState } from "../../lib/types";
import { createStatusGroups } from "./statusItems";

function state(overrides: Partial<AttachmentViewState> = {}): AttachmentViewState {
  return {
    phase: "attached",
    error_code: null,
    attachment_id: "attachment",
    session: {
      target: { kind: "local" },
      session_id: "session",
      name: "shell",
      status: "running",
      terminal_size: {
        columns: 107,
        rows: 24,
        pixel_width: null,
        pixel_height: null,
      },
      next_sequence: "58007",
    },
    input_lease: { held: true, owned_by_client: true },
    layout_lease: { held: false, owned_by_client: false },
    shell_state: {
      shell_type: "unknown",
      cwd: null,
      running_command: null,
      prompt_phase: "unknown",
      tui_hint: "unknown",
      revision: "1",
      observed_sequence: "58006",
    },
    has_applied_content: true,
    reconnect_sequence: null,
    history_gap: false,
    history_loading: false,
    terminal_size_mismatch: false,
    resize_with_window: false,
    resize_control_desired: false,
    message: null,
    ...overrides,
  };
}

function labels(items: ReturnType<typeof createStatusGroups>) {
  return {
    activity: items.activity?.label,
    rows: items.rows.map((entry) => entry.label),
    fields: items.fields.map((entry) => entry.value),
    alerts: items.alerts.map((entry) => entry.label),
  };
}

describe("createStatusGroups", () => {
  it("labels a native process separately from command text and hides it when detached", () => {
    const shell_state = { ...state().shell_state!, foreground_process_name: "sleep" };
    const live = createStatusGroups(state({ shell_state }));
    expect(live.fields).toEqual([{ name: "Process", value: "sleep", copy_label: "Copy process name", raw: "sleep" }]);
    expect(live.activity).toBeNull();
    expect(createStatusGroups(state({ shell_state, phase: "reconnecting" })).fields).toEqual([]);
  });

  it("keeps distinct command and process values without repeating identical labels", () => {
    const fields = (running_command: string) => createStatusGroups(state({
      shell_state: { ...state().shell_state!, prompt_phase: "running", running_command, foreground_process_name: "node" },
    })).fields;
    expect(fields("pnpm dev").map(({ name, value }) => [name, value])).toEqual([
      ["Command", "pnpm dev"], ["Process", "node"],
    ]);
    expect(fields("  node  ")).toEqual([{ name: "Command", value: "  node  ", copy_label: "Copy command", raw: "  node  " }]);
  });

  it("only describes a fully loaded retained window for the focused pane", () => {
    const primary = state({ history_gap: true });
    const pane = {
      phase: "attached", history_gap: false, history_limited: true, history_loading: false,
      input_lease: primary.input_lease, size: null,
    } as const;
    const groups = createStatusGroups(primary, "en", pane);
    expect(groups.alerts).toEqual([]);
    expect(groups.rows).toContainEqual(expect.objectContaining({ key: "history", tone: "normal" }));
    for (const pending of [{ history_gap: true }, { history_loading: true }]) {
      const status = createStatusGroups(primary, "en", { ...pane, ...pending });
      expect(status.rows.some((row) => row.key === "history")).toBe(false);
      expect(labels(status).alerts).toEqual(pending.history_gap ? ["HISTORY GAP"] : []);
    }
  });

  it("reports focus-specific input, history and size with the shared resize mode", () => {
    const groups = createStatusGroups(state({
      resize_with_window: true, layout_lease: { held: true, owned_by_client: true },
    }), "en", {
      phase: "attached", history_gap: true, history_loading: false,
      input_lease: { held: true, owned_by_client: false },
      size: { columns: 38, rows: 18, pixel_width: null, pixel_height: null },
    });
    expect(labels(groups).rows).toEqual(["View only", "Follows window", "38×18"]);
    expect(labels(groups).alerts).toEqual(["HISTORY GAP"]);
  });

  it("describes a manually owned fixed canvas without implying ownership is missing", () => {
    const groups = createStatusGroups(state({ layout_lease: { held: true, owned_by_client: true } }));
    const fixed = groups.rows.find((entry) => entry.label === "Fixed");
    expect(fixed?.title).toContain("owns resize control");
    expect(fixed?.title).toContain("stays fixed");
  });
  it("shows control and geometry state without raw sequence numbers", () => {
    expect(labels(createStatusGroups(state()))).toEqual({
      fields: [], alerts: [],
      rows: ["This window", "Fixed", "107×24"],
    });
  });

  it("orders shell context separately from live terminal indicators", () => {
    const current = state({
      input_lease: { held: true, owned_by_client: false },
      layout_lease: { held: true, owned_by_client: false },
      shell_state: {
        shell_type: "zsh",
        cwd: "/Users/me/project",
        cwd_display: "~/project",
        running_command: null,
        prompt_phase: "editing",
        tui_hint: "alternate_screen",
        revision: "2",
        observed_sequence: "58006",
      },
    });

    expect(labels(createStatusGroups(current))).toEqual({
      activity: "Editing", fields: ["~/project"], alerts: [],
      rows: ["zsh", "Alternate", "View only", "Another client", "107×24"],
    });
  });

  it("shows local scaling independently of manual resize ownership", () => {
    const owner = state({ layout_lease: { held: true, owned_by_client: true } });
    const rows = createStatusGroups(owner, "en", undefined, owner, "scale").rows;
    expect(rows.find((row) => row.label === "Scale")?.title).toContain("owns resize control");
    expect(rows.some((row) => row.label === "Fixed")).toBe(false);
    expect(labels(createStatusGroups(state(), "en", undefined, undefined, "scale")).rows).toContain("Scale");
  });

  it("distinguishes active and pending window sizing", () => {
    const active = state({
      layout_lease: { held: true, owned_by_client: true },
      resize_with_window: true,
    });
    const pending = state({ resize_with_window: true });

    expect(labels(createStatusGroups(active)).rows).toContain("Follows window");
    expect(labels(createStatusGroups(pending)).rows).toContain("Waiting for control");
  });

  it("prioritizes recovery and connection warnings while detached", () => {
    const current = state({
      phase: "reconnecting",
      history_gap: true,
      shell_state: {
        shell_type: "bash",
        cwd: "/work/ctmux",
        running_command: "cargo test",
        prompt_phase: "running",
        tui_hint: "inline",
        revision: "3",
        observed_sequence: "58006",
      },
    });

    expect(labels(createStatusGroups(current))).toEqual({
      activity: "Last known", fields: ["/work/ctmux"],
      rows: ["bash", "107×24"], alerts: ["RECONNECTING", "HISTORY GAP"],
    });
  });

  it("keeps background history loading quiet while connection recovery remains visible", () => {
    const groups = createStatusGroups(state({ phase: "reconnecting", history_gap: true, history_loading: true }));
    expect(groups.alerts.some((entry) => entry.key === "history")).toBe(false);
    expect(groups.alerts.find((entry) => entry.key === "connection")?.label).toBe("RECONNECTING");
  });

  it("distinguishes a missing session from transport failures and a live sibling", () => {
    const failed = state({ phase: "error", error_code: "ssh_host_disconnected",
      shell_state: { ...state().shell_state!, cwd: "/work/project" } });
    const error = createStatusGroups(failed);
    expect(error.current_directory).toBeNull();
    expect(error.activity?.label).toBe("Last known");
    expect(labels(error).alerts).toEqual(["ERROR"]);
    const missing = { ...failed, error_code: "session_not_found" };
    expect(labels(createStatusGroups(missing)).alerts).toEqual(["Missing"]);
    const retained = createStatusGroups(missing, "en", undefined, state({ phase: "attached" }));
    expect(retained.alerts[0].title).toBe("Terminal no longer exists");
    expect(retained.current_directory?.copy_label).toBe("Copy last known folder path");
    const sibling = createStatusGroups(missing, "en", {
      phase: "attached", input_lease: failed.input_lease, size: null, history_gap: false, history_loading: false,
    });
    expect(sibling.phase).toBe("attached");
    expect(sibling.alerts).toEqual([]);
    expect(sibling.current_directory?.copy_label).toBe("Copy folder path");
  });

  it("reports an actual unavailable-history warning after loading completes", () => {
    const groups = createStatusGroups(state({ history_gap: true, history_loading: false }));
    expect(groups.alerts.find((entry) => entry.key === "history")).toMatchObject({
      label: "HISTORY GAP", tone: "warning", title: "Some earlier output is unavailable in this view.",
    });
  });

  it("explains why a view-only attachment cannot send input", () => {
    const unclaimed = createStatusGroups(state({
      input_lease: { held: false, owned_by_client: false },
    }));
    const ownedElsewhere = createStatusGroups(state({
      input_lease: { held: true, owned_by_client: false },
    }));

    expect(unclaimed.rows.find((entry) => entry.key === "input")?.title)
      .toContain("does not own");
    expect(ownedElsewhere.rows.find((entry) => entry.key === "input")?.title)
      .toContain("another attachment");
  });
});
