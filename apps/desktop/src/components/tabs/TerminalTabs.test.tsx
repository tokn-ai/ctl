// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, ViewLayout } from "../../lib/types";
import { initialAttachmentState } from "../../features/attachment/attachmentState";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { sessionKey } from "../../features/targets/targets";
import { hostIdColor } from "../../features/workspace/hostColor";
import { TerminalTabs } from "./TerminalTabs";
import { WorkspaceTabs } from "./WorkspaceTabs";

afterEach(cleanup);

function session(id: string): SessionSummary {
  return {
    target: { kind: "local" },
    session_id: id,
    name: id,
    status: "running",
    terminal_size: {
      columns: 80,
      rows: 24,
      pixel_width: null,
      pixel_height: null,
    },
    next_sequence: "0",
  };
}

function shellState(): ShellStateSummary {
  return {
    shell_type: "zsh",
    cwd: "/workspace",
    running_command: "cargo test",
    prompt_phase: "running",
    tui_hint: "inline",
    revision: "1",
    observed_sequence: "1",
  };
}

describe("TerminalTabs", () => {
  it("marks the active tab and explains that tab close preserves the session", () => {
    const first = session("first");
    const second = session("second");
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[first, second]}
        attachment_states={new Map()}
        shellStates={new Map([[sessionKey(second), shellState()]])}
        activeSessionKey={sessionKey(second)}
        canCreate
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(markup).toContain('aria-label="Workspace tabs"');
    expect(markup).toContain('aria-selected="true"');
    expect(markup).toContain('aria-label="second on local"');
    expect(markup).toContain('class="terminal-tab-name"><bdi>second</bdi>');
    expect(markup).toContain(
      'class="terminal-tab-path"><bdi dir="ltr">/workspace</bdi>',
    );
    expect(markup).toContain('class="terminal-tab-command">cargo test');
    expect(markup).toContain('title="Close tab; keep session running"');
    expect(markup).toContain('aria-label="New tab in current folder"');
  });

  it("keeps a home-relative path in logical filesystem order", () => {
    const first = session("first");
    const homeRelativeState: ShellStateSummary = {
      ...shellState(),
      cwd: "/home/operator/projects/client",
      cwd_display: "~/projects/client",
    };
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[first]}
        attachment_states={new Map()}
        shellStates={new Map([[sessionKey(first), homeRelativeState]])}
        activeSessionKey={sessionKey(first)}
        canCreate
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(markup).toContain(
      'class="terminal-tab-path"><bdi dir="ltr">~/projects/client</bdi>',
    );
    expect(markup).not.toContain("projects/client/~");
  });

  it.each([
    ["connecting", null, "running", "connecting", "Connecting"],
    ["reconnecting", null, "running", "reconnecting", "Reconnecting"],
    ["retry_wait", null, "running", "reconnecting", "Reconnecting"],
    ["disconnected", null, "running", "disconnected", "Disconnected"],
    ["ended", null, "running", "ended", "Ended"],
    ["error", null, "running", "error", "Connection failed"],
    ["error", "automatic_reconnect_timeout", "running", "disconnected", "Disconnected"],
    ["error", "session_not_found", "running", "missing", "Session missing"],
    ["idle", null, "missing", "missing", "Session missing"],
    ["idle", null, "exited", "ended", "Ended"],
  ] as const)("renders %s (%s) with session status %s as %s", (phase, error_code, status, kind, label) => {
    const tab: SessionSummary = { ...session("shell"), status };
    const key = sessionKey(tab);
    const state: AttachmentViewState = { ...initialAttachmentState(), phase, error_code, session: tab };
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[tab]}
        attachment_states={new Map([[key, state]])}
        shellStates={new Map()}
        activeSessionKey={key}
        canCreate
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(markup).toContain(`data-attachment-status="${kind}"`);
    expect(markup).toContain(`class="terminal-tab-status">${label}</span>`);
  });

  it.each([undefined, { local: "#e79acb", "build-server": "#91b7f2" }])("matches terminal and task accents by host ID with preferences %j", (host_colors) => {
    const local = session("local-shell");
    const remote: SessionSummary = {
      ...session("remote-shell"),
      target: {
        kind: "ssh", host_id: "build-server", host_name: "Build", destination: "100.64.0.2",
      },
    };
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[local, remote]}
        attachment_states={new Map()}
        host_colors={host_colors}
        extra_tabs={[{
          tab_key: "task:compile", title: "Compile", host: "Build", host_id: "build-server", status: "running",
        }]}
        shellStates={new Map()}
        activeSessionKey={sessionKey(remote)}
        canCreate
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    const accents = [...markup.matchAll(/style="--host-color:([^"]+)"/g)].map((match) => match[1]);
    expect(accents).toEqual(["#ffffff", host_colors?.["build-server"] ?? hostIdColor("build-server"), host_colors?.["build-server"] ?? hostIdColor("build-server")]);
    expect(markup).toContain('aria-label="remote-shell on Build"');
    expect(markup).toContain('title="remote-shell · Build"');
    expect(markup).toContain('aria-label="Compile on Build"');
    expect(markup).toContain('class="task-state-dot running"');
  });

  it("uses shell icons for single sessions and layout icons for split sessions", () => {
    const single = session("single");
    const split = session("split");
    const layout: ViewLayout = {
      kind: "split",
      axis: "horizontal",
      children: [
        { kind: "terminal", terminal_id: "left" },
        { kind: "terminal", terminal_id: "right" },
      ],
    };
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[single, split]}
        attachment_states={new Map()}
        shellStates={new Map([
          [sessionKey(single), { ...shellState(), shell_type: "fish" }],
          [sessionKey(split), shellState()],
        ])}
        session_layouts={new Map([[sessionKey(split), layout]])}
        activeSessionKey={sessionKey(single)}
        canCreate
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onCreate={vi.fn()}
      />,
    );

    expect(markup).toContain('aria-label="Fish session"');
    expect(markup).toContain('aria-label="2-pane session layout"');
    expect(markup).toContain('aria-description="Fish session · Saved · /workspace — cargo test"');
    expect(markup).toContain('aria-description="2-pane session layout · Saved · /workspace — cargo test"');
    expect(markup).not.toContain('aria-label="Zsh session"');
  });
});

describe("WorkspaceTabs session actions", () => {
  function renderTabs() {
    const local = session("shell");
    const remote: SessionSummary = {
      ...local,
      target: { kind: "ssh", host_id: "builder", host_name: "Builder", destination: "builder" },
    };
    const execute_command = vi.fn();
    render(<WorkspaceTabs
      tabs={[local, remote]}
      attachment_states={new Map()}
      shellStates={new Map()}
      activeSessionKey={sessionKey(local)}
      hosts={[]}
      tasks={[]}
      task_tabs={[]}
      sidebar_visible
      palette_shortcut_label=""
      switch_tab_shortcut_label=""
      can_switch_tab
      canCreate
      on_toggle_sidebar={vi.fn()}
      on_open_task={vi.fn()}
      on_close_task={vi.fn()}
      execute_command={execute_command}
    />);
    return { remote, execute_command };
  }

  it("renames a same-named background tab by its exact session key", () => {
    const { remote, execute_command } = renderTabs();
    const tab = screen.getByRole("tab", { name: "shell on Builder", selected: false });
    fireEvent.contextMenu(tab);
    const actions = within(screen.getByRole("menu", { name: "Actions for shell" }));
    const rename = actions.getByRole("menuitem", { name: "Rename Session" });
    expect(document.activeElement).toBe(rename);
    fireEvent.click(rename);
    expect(execute_command).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.renameSession, { session_key: sessionKey(remote) });
    expect(screen.getByRole("tab", { name: "shell on local" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("opens tab actions from the keyboard and returns focus on Escape", () => {
    const { execute_command } = renderTabs();
    const tab = screen.getByRole("tab", { name: "shell on Builder" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "F10", shiftKey: true });
    const action = screen.getByRole("menuitem", { name: "Rename Session" });
    expect(document.activeElement).toBe(action);
    fireEvent.keyDown(action, { key: "Escape" });
    expect(document.activeElement).toBe(tab);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(execute_command).not.toHaveBeenCalled();
  });
});
