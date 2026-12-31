// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AttachmentViewState, SessionSummary, ShellStateSummary, TaskTab, ViewLayout } from "../../lib/types";
import { initialAttachmentState } from "../../features/attachment/attachmentState";
import { COMMAND_IDS } from "../../features/commands/commandIds";
import { reorderTab, type TabPlacement } from "../../features/tabs/tabState";
import { sessionKey } from "../../features/targets/targets";
import { TabActivityContext, TabActivityStore } from "../../features/terminal/TabActivityContext";
import { hostIdColor } from "../../features/workspace/hostColor";
import { workspaceTabKey } from "../../features/workspace/workspaceModel";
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

function homeFolder(path: string): ShellStateSummary {
  return { ...shellState(), cwd: `/work/${path}`, cwd_display: `~/${path}` };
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
        on_browse={vi.fn()}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    expect(markup).toContain('aria-label="Workspace tabs"');
    expect(markup).toContain('aria-selected="true"');
    expect(markup).toContain('aria-label="second on local"');
    expect(markup).toContain('class="terminal-tab-name"><bdi>second</bdi>');
    expect(markup).toContain('<bdi dir="ltr">workspace</bdi>');
    expect(markup).toContain('class="terminal-tab-command">cargo test');
    expect(markup).toContain('title="Close tab without stopping the session"');
  });

  it.each([
    ["cargo test", "cargo test --workspace", "--workspace"],
    ["cargo", "cargo-watch", "cargo-watch"],
  ])("omits only a complete session name %s from the visible command %s", (name, running_command, activity) => {
    const shell = { ...session("build"), name };
    const key = sessionKey(shell);
    render(<TerminalTabs
      tabs={[shell]}
      attachment_states={new Map()}
      shellStates={new Map([[key, { ...shellState(), running_command }]])}
      activeSessionKey={key}
      on_browse={vi.fn()}
      onSelect={vi.fn()}
      onClose={vi.fn()}
    />);
    const tab = screen.getByRole("tab", { name: `${name} on local` });
    const title = within(tab.querySelector<HTMLElement>(".terminal-tab-title")!);
    expect(title.getByText(name)).toBeTruthy();
    expect(title.getByText(activity)).toBeTruthy();
    expect(tab.title).toContain(running_command);
    expect(tab.title).toContain("Saved");
  });

  it("shows just the folder name and keeps the full home-relative path in the tab description", () => {
    const first = session("first");
    const markup = renderToStaticMarkup(
      <TerminalTabs
        tabs={[first]}
        attachment_states={new Map()}
        shellStates={new Map([[sessionKey(first), homeFolder("projects/client")]])}
        activeSessionKey={sessionKey(first)}
        on_browse={vi.fn()}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    expect(markup).toContain('<bdi dir="ltr">client</bdi>');
    expect(markup).toContain('aria-description="Zsh session · Saved · ~/projects/client — cargo test"');
  });

  it("omits a folder that repeats the session name but keeps the full path in the tooltip and description", () => {
    const client = session("client");
    const key = sessionKey(client);
    render(<TerminalTabs
      tabs={[client]}
      attachment_states={new Map()}
      shellStates={new Map([[key, homeFolder("projects/client")]])}
      activeSessionKey={key}
      on_browse={vi.fn()}
      onSelect={vi.fn()}
      onClose={vi.fn()}
    />);
    const tab = screen.getByRole("tab", { name: "client on local" });
    expect(within(tab).getByText("client")).toBeTruthy();
    expect(tab.querySelector(".terminal-tab-path")).toBeNull();
    expect(tab.title).toContain("~/projects/client — cargo test");
    expect(tab.getAttribute("aria-description")).toContain("~/projects/client — cargo test");
  });

  it("uses the detail line to distinguish live tabs by folder and keeps Live in accessible descriptions", () => {
    const tabs = [session("first"), session("second")].map((tab) => ({ ...tab, name: "Build" }));
    const keys = tabs.map(sessionKey);
    const folders = ["frontend/src", "backend/src"];
    render(<TerminalTabs
      tabs={tabs}
      attachment_states={new Map(keys.map((key) => [key, { ...initialAttachmentState(), phase: "attached" as const }]))}
      shellStates={new Map(keys.map((key, index) => [key, homeFolder(folders[index])]))}
      activeSessionKey={keys[0]}
      on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()}
    />);
    const buttons = screen.getAllByRole("tab", { name: "Build on local" });
    expect(buttons).toHaveLength(2);
    buttons.forEach((button, index) => {
      expect(button.querySelector(".terminal-tab-detail")?.textContent).toBe(`Local·${folders[index]}`);
      expect(button.title).toContain("Live");
      expect(button.getAttribute("aria-description")).toContain(`Live · ~/${folders[index]}`);
    });
  });

  it.each([null, "projects/client"])("keeps Live when the folder is missing or repeats the name (%s)", (path) => {
    const tab = session("client");
    const key = sessionKey(tab);
    render(<TerminalTabs
      tabs={[tab]}
      attachment_states={new Map([[key, { ...initialAttachmentState(), phase: "attached" }]])}
      shellStates={path ? new Map([[key, homeFolder(path)]]) : new Map()}
      activeSessionKey={key}
      on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()}
    />);
    expect(screen.getByRole("tab").querySelector(".terminal-tab-detail")?.textContent).toBe("Local·Live");
  });

  it("distinguishes matching folders within each host without changing the selected session", () => {
    const build = session("build");
    const test = session("test");
    const remote: SessionSummary = {
      ...test, target: { kind: "ssh", host_id: "runner", host_name: "Runner", destination: "runner.example" },
    };
    const select = vi.fn();
    const browse = vi.fn();
    render(<TerminalTabs
      tabs={[build, test, remote]}
      attachment_states={new Map()}
      shellStates={new Map([
        [sessionKey(build), homeFolder("frontend/src")],
        [sessionKey(test), homeFolder("backend/src")],
        [sessionKey(remote), homeFolder("backend/src")],
      ])}
      activeSessionKey={sessionKey(build)}
      on_browse={browse}
      onSelect={select}
      onClose={vi.fn()}
    />);
    const first = screen.getByRole("tab", { name: "build on local" });
    const second = screen.getByRole("tab", { name: "test on local" });
    const third = screen.getByRole("tab", { name: "test on Runner" });
    expect(first.querySelector(".terminal-tab-path")?.textContent).toBe("frontend/src");
    expect(first.querySelector(".terminal-tab-status")?.textContent).toBe("Saved");
    expect(second.querySelector(".terminal-tab-path")?.textContent).toBe("backend/src");
    expect(first.querySelector(".directory-first")?.textContent).toBe("frontend");
    expect(second.querySelector(".directory-first")?.textContent).toBe("backend");
    expect(within(third).getByText("src")).toBeTruthy();
    expect(third.title).toContain("~/backend/src");

    fireEvent.click(second);
    expect(select.mock.lastCall?.[0]).toBe(test);
    second.focus();
    fireEvent.keyDown(second, { key: "ArrowRight" });
    expect(document.activeElement).toBe(third);
    expect(browse).toHaveBeenCalledExactlyOnceWith(sessionKey(remote));
    expect(select).toHaveBeenCalledOnce();
  });

  it.each([
    ["connecting", null, "running", "connecting", "Connecting", "Opening"],
    ["reconnecting", null, "running", "reconnecting", "Reconnecting", "Retrying"],
    ["retry_wait", null, "running", "reconnecting", "Reconnecting", "Retrying"],
    ["disconnected", null, "running", "disconnected", "Disconnected", "Offline"],
    ["disconnected", "session_not_found", "running", "missing", "Session missing", "Missing"],
    ["ended", null, "running", "ended", "Ended", null],
    ["error", null, "running", "error", "Connection failed", "Failed"],
    ["error", "automatic_reconnect_timeout", "running", "disconnected", "Disconnected", "Offline"],
    ["error", "session_not_found", "running", "missing", "Session missing", "Missing"],
    ["idle", null, "missing", "missing", "Session missing", "Missing"],
    ["idle", null, "exited", "ended", "Ended", null],
  ] as const)("renders %s (%s) with session status %s as %s", (phase, error_code, status, kind, label, compact) => {
    const tab: SessionSummary = { ...session("shell"), status };
    const key = sessionKey(tab);
    const state: AttachmentViewState = { ...initialAttachmentState(), phase, error_code, session: tab };
    render(
      <TerminalTabs
        tabs={[tab]}
        attachment_states={new Map([[key, state]])}
        shellStates={new Map([[key, homeFolder("projects/client")]])}
        activeSessionKey={key}
        on_browse={vi.fn()}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const button = screen.getByRole("tab");
    expect(button.dataset.attachmentStatus).toBe(kind);
    expect(button.title).toContain(label);
    expect(button.title).toContain("~/projects/client");
    expect(button.getAttribute("aria-description")).toContain(label);
    const status_line = button.querySelector(".terminal-tab-status")!;
    expect((status_line.querySelector(".tab-status-full") ?? status_line).textContent).toBe(label);
    expect(status_line.querySelector(".tab-status-short")?.textContent ?? null).toBe(compact);
    const path = button.querySelector(".terminal-tab-path");
    if (kind === "missing" || kind === "ended") expect(path?.textContent).toBe("client");
    else expect(path).toBeNull();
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
        on_browse={vi.fn()}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />,
    );

    const accents = [...markup.matchAll(/style="--host-color:([^"]+)"/g)].map((match) => match[1]);
    expect(accents).toEqual(["#ffffff", host_colors?.["build-server"] ?? hostIdColor("build-server"), host_colors?.["build-server"] ?? hostIdColor("build-server")]);
    expect(markup).toContain('aria-label="remote-shell on Build"');
    expect(markup).toContain('title="remote-shell · Build\nSaved"');
    expect(markup).toContain('aria-label="Compile on Build"');
    expect(markup).toContain('title="Compile · Build\nrunning"');
    expect(markup).toContain('class="task-state-icon running"');
  });

  it("replaces the running dot with a completion check in the same selected task tab", () => {
    const task: TaskTab = { kind: "task", host_id: "local", task_id: "build" };
    const run = { run_id: "build-run", started_at_ms: 1 };
    function strip(state: "running" | "completed") {
      return <WorkspaceTabs
        tabs={[]} task_tabs={[task]} hosts={[]} activeSessionKey={workspaceTabKey(task)}
        tasks={[{
          task_id: task.task_id,
          definition: { name: "Build", program: "cargo", arguments: ["build"], working_directory: null, execution_mode: "background" },
          desired_state: state === "running" ? "running" : "stopped",
          active_run: state === "running" ? { ...run, state, ended_at_ms: null, exit_code: null } : null,
          last_run: state === "completed" ? { ...run, state, ended_at_ms: 2, exit_code: 0 } : null,
        }]}
        attachment_states={new Map()} shellStates={new Map()} sidebar_visible can_switch_tab={false}
        palette_shortcut_label="" switch_tab_shortcut_label=""
        on_open_task={vi.fn()} on_close_task={vi.fn()} on_browse={vi.fn()} on_toggle_sidebar={vi.fn()} execute_command={vi.fn()}
      />;
    }

    const mounted = render(strip("running"));
    const tab = screen.getByRole("tab", { name: "Build on Local", selected: true });
    expect(within(tab).getByText("running")).toBeTruthy();
    expect(tab.querySelector(".task-state-icon.running")).not.toBeNull();
    expect(tab.querySelector(".task-state-icon svg")).toBeNull();

    mounted.rerender(strip("completed"));
    expect(screen.getByRole("tab", { name: "Build on Local", selected: true })).toBe(tab);
    expect(within(tab).getByText("completed")).toBeTruthy();
    expect(tab.getAttribute("aria-description")).toBe("completed");
    expect(tab.querySelector(".task-state-icon.running")).toBeNull();
    expect(tab.querySelector('.task-state-icon.completed[aria-hidden="true"] svg')).not.toBeNull();
  });

  it("keeps a shell and a task with similar names distinguishable until one closes", () => {
    const prefix = "Development environment • ";
    const shell = { ...session("dev"), name: prefix + "web" };
    const task = { tab_key: "task:local:build", title: prefix + "worker", host: "Local", status: "running" } as const;
    const strip = (open: boolean) => <TerminalTabs
      tabs={[shell]} extra_tabs={open ? [task] : []} activeSessionKey={sessionKey(shell)}
      attachment_states={new Map()} shellStates={new Map([[sessionKey(shell), shellState()]])}
      onSelect={vi.fn()} onClose={vi.fn()} on_browse={vi.fn()}
    />;
    const { rerender } = render(strip(true));
    const active = screen.getByRole("tab", { name: shell.name + " on local" });
    const background = screen.getByRole("tab", { name: task.title + " on Local" });
    for (const [tab, name] of [[active, shell.name], [background, task.title]] as const) {
      const title = tab.querySelector(".terminal-tab-title .distinct-label");
      expect(title?.textContent).toBe(name);
      expect(title?.querySelector(":scope > bdi")?.textContent).toBe(name.slice(prefix.length + 1));
      expect(tab.title).toContain(name);
    }
    rerender(strip(false));
    expect(active.querySelector(".distinct-label")).toBeNull();
    expect(active.querySelector(".terminal-tab-name")?.textContent).toBe(shell.name);
  });

  it("retains complete host labels when similar names belong to a task and a shell", () => {
    const remote: SessionSummary = {
      ...session("build"),
      target: { kind: "ssh", host_id: "pool-a", host_name: "Build pool 01", destination: "pool-a" },
    };
    const extra = { tab_key: "task:pool-b:build", title: "build", host: "Build pool 02", status: "running" } as const;
    const tabs = (with_task: boolean) => <TerminalTabs
      tabs={[remote]} extra_tabs={with_task ? [extra] : []} activeSessionKey={sessionKey(remote)}
      attachment_states={new Map()} shellStates={new Map()}
      onSelect={vi.fn()} onClose={vi.fn()} on_browse={vi.fn()}
    />;
    const { rerender } = render(tabs(true));
    for (const number of ["1", "2"]) {
      const host = `Build pool 0${number}`;
      const tab = screen.getByRole("tab", { name: `build on ${host}` });
      expect(tab.title).toContain(host);
      expect(tab.querySelector(".terminal-tab-host")?.textContent).toBe(host);
      expect(tab.querySelector(".distinct-label > bdi")?.textContent).toBe(number);
    }
    rerender(tabs(false));
    const remaining = screen.getByRole("tab", { name: "build on Build pool 01", selected: true });
    expect(remaining.querySelector(".distinct-label")).toBeNull();
    expect(within(remaining).getByText("Build pool 01")).toBeTruthy();
  });

  it("describes zoomed background tabs and restores their layout icons when shared zoom ends", () => {
    const single = session("single");
    const split = session("split");
    const tabs = (zoomed: boolean) => <TerminalTabs
      tabs={[single, split]} attachment_states={new Map()} shellStates={new Map()}
      activeSessionKey={sessionKey(single)}
      zoomed_session_keys={new Set(zoomed ? [sessionKey(split)] : [])}
      on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()}
    />;
    const page = render(tabs(true));
    const background = screen.getByRole("tab", { selected: false });
    expect(background.getAttribute("aria-description")).toContain("Pane zoomed");
    expect(background.title).toContain("Pane zoomed");
    expect(background.querySelector(".terminal-tab-zoom")).toBeTruthy();
    page.rerender(tabs(false));
    expect(background.title).not.toContain("Pane zoomed");
    expect(background.querySelector(".terminal-tab-zoom")).toBeNull();
  });

  it("graphs htop CPU samples in the shell icon slot without replacing a layout or zoom icon", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const cpu = { extension_id: "htop", name: "htop", kind: "metric", metric: "CPU" } as const;
    const tabs = [session("single"), session("split"), session("zoomed")];
    const [single, split, zoomed] = tabs.map(sessionKey);
    const layout: ViewLayout = { kind: "split", axis: "vertical", children: [
      { kind: "terminal", terminal_id: "a" }, { kind: "terminal", terminal_id: "b" },
    ] };
    for (const key of [single, split, zoomed]) store.update(key, pane, { ...cpu, samples: [50] });
    render(<TabActivityContext value={store}>
      <TerminalTabs tabs={tabs} attachment_states={new Map()} shellStates={new Map()}
        session_layouts={new Map([[split, layout]])} zoomed_session_keys={new Set([zoomed])}
        activeSessionKey={single} on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()} />
    </TabActivityContext>);
    const tab = screen.getByRole("tab", { name: "single on local" });
    expect(tab.querySelector('[data-tab-activity="metric"] polyline')?.getAttribute("points")).toBe("1,8 15,8");
    expect(tab.title).toContain("htop CPU 50%");
    expect(screen.getByRole("img", { name: "2-pane session layout" })).toBeTruthy();
    expect(document.querySelector(".terminal-tab-zoom")).toBeTruthy();
    expect(document.querySelectorAll('[data-tab-activity="metric"]')).toHaveLength(1);
    act(() => store.update(single, pane, { ...cpu, samples: [50, 0, 100] }));
    expect(tab.querySelector("polyline")?.getAttribute("points")).toBe("1,8 8,14 15,2");
    expect(tab.getAttribute("aria-description")).toContain("htop CPU 100%");
    expect(tab.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
    act(() => store.update(single, pane, null));
    expect(tab.querySelector(".tab-icon")).toBeTruthy();
  });

  it("uses an extension's display name and metric in the tooltip and accessible description", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const shell = session("monitor");
    const key = sessionKey(shell);
    const extension = { extension_id: "custom.resources", name: "Resource Watch" };
    store.update(key, pane, { ...extension, kind: "metric", metric: "Memory", samples: [42.5] });
    render(<TabActivityContext value={store}>
      <TerminalTabs tabs={[shell]} attachment_states={new Map()} shellStates={new Map()}
        activeSessionKey={key} on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()} />
    </TabActivityContext>);
    const tab = screen.getByRole("tab", { name: "monitor on local" });
    expect(tab.title).toContain("Resource Watch Memory 42.5%");
    expect(tab.getAttribute("aria-description")).toContain("Resource Watch Memory 42.5%");
    act(() => store.update(key, pane, { ...extension, kind: "attention", reason: "other" }));
    expect(tab.title).toContain("Resource Watch needs your attention");
    expect(tab.title).not.toContain(extension.extension_id);
  });

  it("distinguishes an active build, an indeterminate task, and separate unread output", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const build = session("build");
    const key = sessionKey(build);
    const cargo = { extension_id: "cargo", name: "Cargo", kind: "progress" } as const;
    store.update(key, pane, { ...cargo, percent: 0 });
    store.update("task", pane, { extension_id: "codex", name: "Codex", kind: "running" });
    render(<TabActivityContext value={store}>
      <TerminalTabs tabs={[build]} attachment_states={new Map()} shellStates={new Map()}
        extra_tabs={[{ tab_key: "task", title: "Assistant", host: "local", status: "running" }]}
        pinned_tab_keys={[key]} unseen_output_keys={new Set(["task"])}
        activeSessionKey={key} on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()} />
    </TabActivityContext>);
    const tab = screen.getByRole("tab", { name: "build on local", selected: true });
    const ring = tab.querySelector('[data-tab-activity="progress"]')!;
    expect(tab.querySelector(".terminal-tab-pin")).toBeTruthy();
    expect(ring.getAttribute("data-percent")).toBe("0");
    expect(ring.hasAttribute("aria-hidden")).toBe(true);
    expect(tab.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
    act(() => store.update(key, pane, { ...cargo, percent: 65 }));
    expect(ring.querySelector("[stroke-dasharray]")?.getAttribute("stroke-dasharray")).toBe("65 100");
    expect(tab.getAttribute("aria-description")).toContain("Cargo progress 65%");
    act(() => store.update(key, pane, { ...cargo, percent: null }));
    expect(ring.hasAttribute("data-percent")).toBe(false);
    expect(tab.title).toContain("Cargo working");
    const task = screen.getByRole("tab", { name: "Assistant on local" });
    expect(task.querySelector(".task-state-icon.running")).toBeTruthy();
    expect(task.getAttribute("aria-description")).toContain("Codex working · Unseen output");
    expect(task.querySelector('[data-tab-activity="running"] circle[fill="currentColor"]')).toBeTruthy();
    act(() => store.update("task", pane, null));
    expect(task.querySelector(".tab-progress")).toBeNull();
    expect(task.parentElement?.hasAttribute("data-unseen-output")).toBe(true);
  });

  it("replaces the spinner with the current Codex prompt even on the selected tab", () => {
    const store = new TabActivityStore();
    const pane = Symbol();
    const shell = session("assistant");
    const key = sessionKey(shell);
    const codex = { extension_id: "codex", name: "Codex" };
    store.update(key, pane, { ...codex, kind: "running" });
    store.update("task", pane, { ...codex, kind: "attention", reason: "approval" });
    render(<TabActivityContext value={store}>
      <TerminalTabs tabs={[shell]} attachment_states={new Map()} shellStates={new Map()}
        extra_tabs={[{ tab_key: "task", title: "Task", host: "local", status: "running" }]}
        unseen_output_keys={new Set(["task"])} activeSessionKey={key}
        on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()} />
    </TabActivityContext>);
    const selected = screen.getByRole("tab", { name: "assistant on local", selected: true });
    expect(selected.querySelector(".tab-progress")).toBeTruthy();
    for (const [reason, label] of [
      ["question", "Codex has a question"],
      ["approval", "Codex needs approval"],
      ["auth", "Codex needs you to sign in"],
      ["other", "Codex needs your attention"],
    ] as const) {
      act(() => store.update(key, pane, { ...codex, kind: "attention", reason }));
      const marker = selected.querySelector('[data-tab-activity="attention"]');
      expect(marker?.getAttribute("data-reason")).toBe(reason);
      expect(selected.querySelector(".tab-progress")).toBeNull();
      expect(selected.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
      expect(selected.getAttribute("aria-description")).toContain(label);
      expect(selected.title).toContain(label);
    }
    act(() => store.update(key, pane, { ...codex, kind: "running" }));
    expect(selected.querySelector(".tab-attention")).toBeNull();
    expect(selected.title).toContain("Codex working");

    const task = screen.getByRole("tab", { name: "Task on local" });
    expect(task.getAttribute("aria-description")).toContain("Codex needs approval · Unseen output");
    expect(task.querySelectorAll(".tab-attention circle")).toHaveLength(1);
    expect(task.parentElement?.hasAttribute("data-marker")).toBe(true);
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
        on_browse={vi.fn()}
        onSelect={vi.fn()}
        onClose={vi.fn()}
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
  function renderTabs(can_rename?: (key: string) => boolean) {
    const local = session("shell");
    const remote: SessionSummary = {
      ...local,
      target: { kind: "ssh", host_id: "builder", host_name: "Builder", destination: "builder" },
    };
    const execute_command = vi.fn();
    render(<WorkspaceTabs
      can_rename={can_rename}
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
      on_browse={vi.fn()}
      on_toggle_sidebar={vi.fn()}
      on_open_task={vi.fn()}
      on_close_task={vi.fn()}
      execute_command={execute_command}
    />);
    return { remote, execute_command };
  }

  it("returns to the same background tab when a resize dismisses its menu", () => {
    const { execute_command } = renderTabs();
    const tab = screen.getByRole("tab", { name: "shell on Builder" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "F10", shiftKey: true });
    expect(screen.getByRole("menu").contains(document.activeElement)).toBe(true);
    fireEvent.resize(window);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(tab);
    expect(tab.getAttribute("aria-selected")).toBe("false");
    expect(execute_command).not.toHaveBeenCalled();
  });

  it("uses the target tab's eligibility when disabling rename", () => {
    const can_rename = vi.fn(() => false);
    const { remote, execute_command } = renderTabs(can_rename);
    const tab = screen.getByRole("tab", { name: "shell on Builder" });
    tab.focus();
    expect(fireEvent.keyDown(tab, { key: "F2" })).toBe(true);
    expect(can_rename).toHaveBeenCalledWith(sessionKey(remote));
    expect(execute_command).not.toHaveBeenCalled();
    fireEvent.contextMenu(tab);
    expect(can_rename).toHaveBeenCalledWith(sessionKey(remote));
    expect(screen.getByRole("menuitem", { name: "Rename session…" })).toHaveProperty("disabled", true);
    expect(screen.queryByText("F2")).toBeNull();
  });

  it("never redirects a task tab or a close button's F2 to the active shell", () => {
    const shell = session("shell");
    const rename = vi.fn();
    render(<TerminalTabs tabs={[shell]} activeSessionKey={sessionKey(shell)}
      extra_tabs={[{ tab_key: "task:local:build", title: "Build", host: "Local", status: "running" }]}
      attachment_states={new Map()} shellStates={new Map()} on_browse={vi.fn()}
      onSelect={vi.fn()} onClose={vi.fn()} on_rename={rename} />);
    for (const control of [
      screen.getByRole("tab", { name: "Build on Local" }),
      screen.getByRole("button", { name: "Close shell tab" }),
    ]) {
      control.focus();
      expect(fireEvent.keyDown(control, { key: "F2" })).toBe(true);
    }
    expect(rename).not.toHaveBeenCalled();
  });

  it("renames a same-named background tab by its exact session key", () => {
    const { remote, execute_command } = renderTabs();
    const tab = screen.getByRole("tab", { name: "shell on Builder", selected: false });
    fireEvent.contextMenu(tab);
    const actions = within(screen.getByRole("menu", { name: "Actions for shell" }));
    const rename = actions.getByRole("menuitem", { name: "Rename session…" });
    expect(document.activeElement).toBe(rename);
    fireEvent.click(rename);
    expect(execute_command).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.renameSession, { session_key: sessionKey(remote) });
    expect(screen.getByRole("tab", { name: "shell on local" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("closes the focused background tab from the keyboard without activating it", async () => {
    const user = userEvent.setup();
    const { remote, execute_command } = renderTabs();
    const active = screen.getByRole("tab", { selected: true });
    screen.getByRole("tab", { name: "shell on Builder" }).focus();
    await user.keyboard("{Shift>}{F10}{/Shift}{End}");
    const close = screen.getByRole("menuitem", { name: "Close tab" });
    expect(screen.queryByRole("menuitem", { name: "Close other tabs" })).toBeNull();
    expect(close.getAttribute("aria-description")).toBe("Keeps the session in the list");
    expect(document.activeElement).toBe(close);
    expect(close.previousElementSibling?.getAttribute("role")).toBe("separator");
    await user.keyboard("{Enter}");
    expect(execute_command).toHaveBeenCalledExactlyOnceWith(COMMAND_IDS.disconnect, { session_key: sessionKey(remote) });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(active);
  });

  it("opens tab actions from the keyboard and returns focus on Escape", () => {
    const { execute_command } = renderTabs();
    const tab = screen.getByRole("tab", { name: "shell on Builder" });
    tab.focus();
    fireEvent.keyDown(tab, { key: "F10", shiftKey: true });
    const action = screen.getByRole("menuitem", { name: "Rename session…" });
    expect(document.activeElement).toBe(action);
    fireEvent.keyDown(action, { key: "Escape" });
    expect(document.activeElement).toBe(tab);
    expect(fireEvent.keyDown(tab, { key: "Escape", repeat: true })).toBe(false);
    fireEvent.keyUp(tab, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(execute_command).not.toHaveBeenCalled();
  });
});

describe("tab pinning", () => {
  const shell = session("shell");
  const task_key = "task:local:build";
  const task = { tab_key: task_key, title: "Build", host: "Local", status: "running" } as const;

  it.each([
    { label: "shell on local", key: sessionKey(shell), tabs: [shell], extra_tabs: [] },
    { label: "Build on Local", key: task_key, tabs: [], extra_tabs: [task] },
  ])("offers pin and unpin for a single $label tab", ({ label, key, tabs, extra_tabs }) => {
    const toggle = vi.fn();
    const select = vi.fn();
    function strip(pinned: boolean) {
      return <TerminalTabs tabs={tabs} extra_tabs={extra_tabs} activeSessionKey={key}
        attachment_states={new Map()} shellStates={new Map()}
        pinned_tab_keys={pinned ? [key] : []} on_toggle_pin={toggle}
        on_browse={vi.fn()} onSelect={select} on_select_extra={select} onClose={vi.fn()} />;
    }
    const mounted = render(strip(false));
    const tab = screen.getByRole("tab", { name: label });
    fireEvent.keyDown(tab, { key: "F10", shiftKey: true });
    const pin = screen.getByRole("menuitem", { name: "Pin tab" });
    expect(document.activeElement).toBe(pin);
    fireEvent.click(pin);
    expect(toggle).toHaveBeenCalledExactlyOnceWith(key);
    expect(document.activeElement).toBe(tab);

    mounted.rerender(strip(true));
    expect(tab.parentElement?.getAttribute("data-pinned")).toBe("true");
    expect(tab.getAttribute("aria-description")).toContain("Pinned tab");
    fireEvent.contextMenu(tab);
    fireEvent.click(screen.getByRole("menuitem", { name: "Unpin tab" }));
    expect(toggle.mock.calls).toEqual([[key], [key]]);
    expect(select).not.toHaveBeenCalled();
    mounted.rerender(strip(false));
    expect(tab.getAttribute("aria-description")).not.toContain("Pinned tab");
  });

  it("pins a background task by key while preserving its unseen marker and the selected shell", () => {
    const select = vi.fn();
    function Fixture() {
      const [pins, setPins] = useState<string[]>([]);
      return <TerminalTabs tabs={[shell]} extra_tabs={[task]} activeSessionKey={sessionKey(shell)}
        attachment_states={new Map()} shellStates={new Map()}
        unseen_output_keys={new Set([task_key])} pinned_tab_keys={pins}
        on_toggle_pin={(key) => setPins([key])}
        on_browse={vi.fn()} onSelect={select} on_select_extra={select} onClose={vi.fn()} />;
    }
    render(<Fixture />);
    const background = screen.getByRole("tab", { name: "Build on Local", selected: false });
    fireEvent.contextMenu(background);
    fireEvent.click(screen.getByRole("menuitem", { name: "Pin tab" }));
    expect(screen.getAllByRole("tab")[0]).toBe(background);
    expect(background.parentElement?.getAttribute("data-pinned")).toBe("true");
    expect(background.getAttribute("aria-description")).toContain("Pinned tab · Unseen output");
    expect(background.querySelector(".task-state-icon.running")).not.toBeNull();
    expect(background.querySelector(".terminal-tab-pin")).not.toBeNull();
    expect(document.activeElement).toBe(background);
    expect(screen.getByRole("tab", { selected: true }).textContent).toContain("shell");
    expect(select).not.toHaveBeenCalled();
  });
});

describe("workspace tab group actions", () => {
  const pinned = session("pinned");
  const first = session("first");
  const last = session("last");
  const task: TaskTab = { kind: "task", host_id: "local", task_id: "build" };
  const task_key = workspaceTabKey(task);
  const order = [sessionKey(pinned), sessionKey(first), task_key, sessionKey(last)];

  function renderGroup(pins = [sessionKey(pinned)], closing_tab_keys?: ReadonlySet<string>) {
    const close = vi.fn();
    const other_action = vi.fn();
    function strip(extra: SessionSummary[] = []) {
      return <WorkspaceTabs tabs={[pinned, first, last, ...extra]} task_tabs={[task]} hosts={[]} tasks={[]}
        activeSessionKey={sessionKey(first)} pinned_tab_keys={pins} tab_order={order} closing_tab_keys={closing_tab_keys}
        attachment_states={new Map()} shellStates={new Map()}
        sidebar_visible on_toggle_sidebar={vi.fn()} palette_shortcut_label="" switch_tab_shortcut_label="" can_switch_tab
        on_close_group={close} on_open_task={other_action} on_close_task={other_action}
        on_browse={other_action} execute_command={other_action} />;
    }
    const mounted = render(strip());
    return { close, other_action, addTab: () => mounted.rerender(strip([session("new")])) };
  }

  it("scopes a keyboard request to the right of a background task and returns focus to it", async () => {
    const user = userEvent.setup();
    const { close, other_action } = renderGroup();
    const trigger = screen.getByRole("tab", { name: "Saved task on Local" });
    trigger.focus();
    await user.keyboard("{Shift>}{F10}{/Shift}{End}");
    expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "Close tab" }));
    await user.keyboard("{ArrowUp}");
    const right = screen.getByRole("menuitem", { name: "Close tabs to the right" });
    expect(document.activeElement).toBe(right);
    expect(right.getAttribute("aria-description")).toBe("1 tab");
    expect(within(right).getByText("1")).toBeTruthy();
    expect(screen.getAllByText("Keeps pinned tabs")).toHaveLength(1);
    expect(right.querySelector("svg")).toBeNull();
    await user.keyboard("{Enter}");
    expect(close).toHaveBeenCalledExactlyOnceWith(task_key, "right", [sessionKey(last)]);
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
    expect(other_action).not.toHaveBeenCalled();
  });

  it("keeps the original target set when a tab arrives and omits an identical right-side action", () => {
    const { close, other_action, addTab } = renderGroup();
    const trigger = screen.getByRole("tab", { name: "first on local" });
    fireEvent.contextMenu(trigger);
    addTab();
    expect(screen.queryByRole("menuitem", { name: "Close tabs to the right" })).toBeNull();
    const others = screen.getByRole("menuitem", { name: "Close other tabs" });
    expect(others.getAttribute("aria-description")).toBe("2 tabs · Keeps pinned tabs");
    fireEvent.click(others);
    expect(close).toHaveBeenCalledExactlyOnceWith(sessionKey(first), "others", [task_key, sessionKey(last)]);
    expect(document.activeElement).toBe(trigger);
    expect(other_action).not.toHaveBeenCalled();
  });

  it("omits both group actions when all other tabs are pinned", () => {
    const { close } = renderGroup([sessionKey(pinned), task_key, sessionKey(last)]);
    const trigger = screen.getByRole("tab", { name: "first on local" });
    fireEvent.contextMenu(trigger);
    expect(screen.queryByRole("menuitem", { name: /^Close (other tabs|tabs to the right)$/ })).toBeNull();
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    fireEvent.keyUp(window, { key: "Escape" });
    expect(document.activeElement).toBe(trigger);
    expect(close).not.toHaveBeenCalled();
  });

  it("omits the pin note without pins and skips pending tabs in counts and navigation", () => {
    const { close, other_action } = renderGroup([], new Set([sessionKey(first), task_key]));
    const trigger = screen.getByRole("tab", { name: "pinned on local" });
    for (const name of ["first on local", "Saved task on Local"]) {
      const busy = screen.getByRole("tab", { name });
      expect(busy.getAttribute("aria-busy")).toBe("true");
      expect(within(busy).getByText("Closing…")).toBeTruthy();
      expect(busy.getAttribute("aria-description")).toContain("Closing…");
      expect(busy.title).toContain("Closing…");
      fireEvent.click(busy);
      fireEvent.contextMenu(busy);
      expect(screen.queryByRole("menu")).toBeNull();
    }
    expect(other_action).not.toHaveBeenCalled();
    fireEvent.keyDown(trigger, { key: "ArrowRight" });
    expect(other_action).toHaveBeenCalledExactlyOnceWith(sessionKey(last));
    fireEvent.contextMenu(trigger);
    const others = screen.getByRole("menuitem", { name: "Close other tabs" });
    expect(others.getAttribute("aria-description")).toBe("1 tab");
    expect(screen.queryByText("Keeps pinned tabs")).toBeNull();
    fireEvent.click(others);
    expect(close).toHaveBeenCalledExactlyOnceWith(sessionKey(pinned), "others", [sessionKey(last)]);
  });
});

it("marks unseen shell and task tabs while keeping the tab switcher icon free of numbers", () => {
  const local = session("shell");
  const remote: SessionSummary = {
    ...local,
    target: { kind: "ssh", host_id: "builder", host_name: "Builder", destination: "builder" },
  };
  const task: TaskTab = { kind: "task", host_id: "local", task_id: "build" };
  function strip(unseen_output_keys: ReadonlySet<string>) {
    return <WorkspaceTabs
      tabs={[local, remote]}
      attachment_states={new Map()}
      shellStates={new Map([[sessionKey(remote), shellState()]])}
      unseen_output_keys={unseen_output_keys}
      activeSessionKey={sessionKey(local)}
      hosts={[]}
      tasks={[]}
      task_tabs={[task]}
      sidebar_visible
      palette_shortcut_label=""
      switch_tab_shortcut_label="Ctrl+Shift+O"
      can_switch_tab
      on_browse={vi.fn()}
      on_toggle_sidebar={vi.fn()}
      on_open_task={vi.fn()}
      on_close_task={vi.fn()}
      execute_command={vi.fn()}
      on_reorder={vi.fn()}
    />;
  }

  const mounted = render(strip(new Set([sessionKey(remote), workspaceTabKey(task)])));
  const button = screen.getByRole("button", { name: "Switch tab" });
  expect(button.textContent).toBe("");
  expect(button.getAttribute("aria-description")).toBe("2 tabs with unseen output");
  expect(button.title).toBe("Switch tab (Ctrl+Shift+O)\n2 tabs with unseen output");
  const local_tab = screen.getByRole("tab", { name: "shell on local", selected: true });
  const remote_tab = screen.getByRole("tab", { name: "shell on Builder", selected: false });
  const task_tab = screen.getByRole("tab", { name: "Saved task on Local", selected: false });
  expect(local_tab.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
  expect(remote_tab.parentElement?.hasAttribute("data-unseen-output")).toBe(true);
  expect(remote_tab.getAttribute("aria-description")).toContain("Saved · Unseen output · /workspace — cargo test");
  expect(remote_tab.getAttribute("title")).toContain("Unseen output");
  expect(task_tab.parentElement?.hasAttribute("data-unseen-output")).toBe(true);
  expect(task_tab.getAttribute("aria-description")).toContain("Unseen output");
  expect(task_tab.querySelector(".task-state-icon")).not.toBeNull();
  expect(screen.getByRole("status").textContent).toBe("");

  mounted.rerender(strip(new Set([workspaceTabKey(task)])));
  expect(button.textContent).toBe("");
  expect(button.getAttribute("aria-description")).toBe("1 tab with unseen output");

  mounted.rerender(strip(new Set(Array.from({ length: 27 }, (_, i) => String(i)))));
  expect(button.textContent).toBe("");
  expect(button.getAttribute("aria-description")).toBe("27 tabs with unseen output");
  expect(button.title).toContain("27 tabs with unseen output");

  mounted.rerender(strip(new Set()));
  expect(button.textContent).toBe("");
  expect(button.hasAttribute("aria-description")).toBe(false);
  expect(button.title).toBe("Switch tab (Ctrl+Shift+O)");
  expect(screen.getByRole("tab", { name: "shell on Builder" })).toBe(remote_tab);
  expect(remote_tab.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
  expect(remote_tab.getAttribute("aria-description")).not.toContain("Unseen output");
  expect(task_tab.parentElement?.hasAttribute("data-unseen-output")).toBe(false);
  expect(task_tab.getAttribute("aria-description")).not.toContain("Unseen output");
});

describe("tab reordering", () => {
  const first = session("first");
  const last = session("last");
  const task_key = "task:local:build";
  const order = [sessionKey(first), task_key, sessionKey(last)];

  beforeEach(() => {
    vi.stubGlobal("PointerEvent", class extends MouseEvent {
      constructor(type: string, { pointerId = 0, pointerType = "", ...init }: PointerEventInit = {}) {
        super(type, init);
        Object.defineProperties(this, { pointerId: { value: pointerId }, pointerType: { value: pointerType } });
      }
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  function renderReorderable(viewport_width = 300, pinned_tab_keys: string[] = []) {
    const resume = vi.fn();
    const select = vi.fn();
    const browse = vi.fn();
    const reorder = vi.fn();
    const close = vi.fn();

    function Fixture({ active_key = sessionKey(first), unseen }: { active_key?: string; unseen?: ReadonlySet<string> }) {
      const [current, setOrder] = useState(order);
      return <TerminalTabs tabs={[first, last]} tab_order={current} pinned_tab_keys={pinned_tab_keys}
        extra_tabs={[{ tab_key: task_key, title: "Build", host: "Local", status: "running" }]}
        attachment_states={new Map()} shellStates={new Map()}
        activeSessionKey={active_key} unseen_output_keys={unseen}
        on_resume={resume} on_browse={browse} onSelect={select} on_select_extra={select} onClose={close}
        on_reorder={(key, anchor_key, side: TabPlacement["side"]) => {
          reorder(key, anchor_key, side);
          setOrder((previous) => reorderTab(previous, key, { anchor_key, side }, pinned_tab_keys));
        }} />;
    }

    const mounted = render(<Fixture />);
    const list = screen.getByRole("tablist");
    Object.defineProperties(list, { scrollWidth: { value: 300, configurable: true }, clientWidth: { get: () => viewport_width } });
    vi.spyOn(list, "getBoundingClientRect").mockImplementation(() => new DOMRect(0, 0, viewport_width, 40));
    for (const child of list.children) {
      vi.spyOn(child, "getBoundingClientRect").mockImplementation(() =>
        new DOMRect([...list.children].indexOf(child) * 100 - list.scrollLeft, 0, 100, 40));
    }
    return {
      list, browse, select, reorder, close, resume,
      show: (active_key: string, unseen?: ReadonlySet<string>) => mounted.rerender(<Fixture active_key={active_key} unseen={unseen} />),
      resize: (width: number) => { viewport_width = width; },
      unmount: mounted.unmount,
      first_tab: screen.getByRole("tab", { name: "first on local" }),
      task_tab: screen.getByRole("tab", { name: "Build on Local" }),
      last_tab: screen.getByRole("tab", { name: "last on local" }),
      keys: () => [...list.children].map((child) => child.getAttribute("data-tab-key")),
    };
  }

  const pointer = (clientX: number, clientY = 20) => ({ pointerId: 1, pointerType: "mouse", button: 0, clientX, clientY });

  it("keeps one Tab stop for the selected session or task and falls back to the first pinned tab", () => {
    const { first_tab, last_tab, task_tab, list, show } = renderReorderable(300, [task_key]);
    const stops = () => [...list.querySelectorAll("button")].filter((button) => button.tabIndex === 0);
    expect(stops()).toEqual([first_tab]);
    show(sessionKey(last));
    expect(stops()).toEqual([last_tab]);
    show(task_key);
    expect(stops()).toEqual([task_tab]);
    show("missing");
    expect(stops()).toEqual([task_tab]);
    expect(list.querySelector('[aria-selected="true"]')).toBeNull();
  });

  it("enters the selected title in either direction and skips background tabs and close buttons", () => {
    const browse = vi.fn();
    const select = vi.fn();
    const close = vi.fn();
    render(<TerminalTabs tabs={[first, last]} activeSessionKey={sessionKey(last)}
      leading_actions={<button>Before</button>} trailing_actions={<button>After</button>}
      attachment_states={new Map()} shellStates={new Map()}
      on_browse={browse} onSelect={select} onClose={close} />);
    const before = screen.getByText("Before");
    const after = screen.getByText("After");
    const active = screen.getByRole("tab", { selected: true });
    before.focus();
    const press = (shiftKey = false) => fireEvent.keyDown(document.activeElement!, { key: "Tab", shiftKey });
    expect(press(true)).toBe(true);
    expect(fireEvent.keyDown(before, { key: "Tab", ctrlKey: true })).toBe(true);
    for (const [shift, expected] of [[false, active], [false, after], [true, active], [true, before]] as const) {
      expect(press(shift)).toBe(false);
      expect(document.activeElement).toBe(expected);
    }
    expect(browse).not.toHaveBeenCalled();
    expect(select).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
  });

  it("only closes on a completed middle click and never starts a reorder", () => {
    const { first_tab, last_tab, browse, select, close, reorder } = renderReorderable();
    first_tab.focus();
    const title = within(last_tab).getByText("last");
    fireEvent.pointerDown(title, { ...pointer(250), button: 1 });
    expect(fireEvent.mouseDown(title, { button: 1 })).toBe(false);
    fireEvent.pointerMove(title, pointer(15));
    fireEvent.pointerUp(first_tab, { ...pointer(15), button: 1 });
    expect(reorder).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
    const auxiliary = (button: number) =>
      fireEvent(title, new MouseEvent("auxclick", { bubbles: true, button, cancelable: true }));
    expect(auxiliary(2)).toBe(true);
    expect(close).not.toHaveBeenCalled();
    fireEvent.mouseDown(title, { button: 1 });
    expect(auxiliary(1)).toBe(false);
    expect(close).toHaveBeenCalledExactlyOnceWith(last);
    expect(document.activeElement).toBe(first_tab);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
  });

  it("returns keyboard focus from a closing background tab's × to the selected tab", () => {
    const { first_tab, close } = renderReorderable();
    const button = screen.getByRole("button", { name: "Close last tab" });
    button.focus();
    fireEvent.click(button);
    expect(close).toHaveBeenCalledExactlyOnceWith(last);
    expect(document.activeElement).toBe(first_tab);
  });

  it("keeps tab actions open after revealing the tab until its position changes", () => {
    const { list, last_tab } = renderReorderable(180);
    list.scrollLeft = 120;
    fireEvent.keyDown(last_tab, { key: "F10", shiftKey: true });
    const menu = screen.getByRole("menu");
    fireEvent.scroll(list);
    expect(screen.getByRole("menu")).toBe(menu);
    expect(menu.contains(document.activeElement)).toBe(true);
    list.scrollLeft = 60;
    fireEvent.scroll(list);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("reveals the whole selected shell or task and preserves manual scrolling on rerender", () => {
    const { first_tab, list, show, select } = renderReorderable(180);
    first_tab.focus();
    show(task_key);
    // The select button already fits. Only the close area is clipped.
    expect(list.scrollLeft).toBe(20);
    show(sessionKey(last));
    expect(list.scrollLeft).toBe(120);
    expect(document.activeElement).toBe(first_tab);
    expect(select).not.toHaveBeenCalled();

    list.scrollLeft = 0;
    fireEvent.scroll(list);
    show(sessionKey(last));
    expect(list.scrollLeft).toBe(0);
    list.scrollLeft = 120;
    show(task_key);
    expect(list.scrollLeft).toBe(100);
    show(sessionKey(first));
    expect(list.scrollLeft).toBe(0);
  });

  function observeTabResize() {
    let notify!: () => void;
    const disconnect = vi.fn();
    vi.stubGlobal("ResizeObserver", class {
      constructor(callback: () => void) { notify = callback; }
      observe() {}
      disconnect = disconnect;
    });
    return { resized: () => act(() => notify()), disconnect };
  }

  it("shows scroll controls outside the tablist only while the strip overflows", () => {
    const { resized } = observeTabResize();
    const { list, resize } = renderReorderable();
    resized();
    expect(screen.queryByRole("button", { name: /^Scroll tabs/ })).toBeNull();

    resize(180);
    resized();
    const left = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs left" });
    const right = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs right" });
    expect(list.contains(left)).toBe(false);
    expect(list.contains(right)).toBe(false);
    expect(left.getAttribute("aria-disabled")).toBe("true");
    expect(left.tabIndex).toBe(-1);
    expect(right.tabIndex).toBe(0);

    list.scrollLeft = 60;
    fireEvent.scroll(list);
    expect(left.tabIndex).toBe(0);
    expect(right.tabIndex).toBe(0);
    list.scrollLeft = 120;
    fireEvent.scroll(list);
    expect(left.tabIndex).toBe(0);
    expect(right.tabIndex).toBe(-1);

    // Just after a sharp shrink, the stale tab widths can fit only if
    // we count space the arrows still need. Keep both controls mounted.
    Object.defineProperty(list.parentElement!, "clientWidth", { value: 300 });
    resize(249);
    resized();
    expect(screen.getByRole("button", { name: "Scroll tabs right" })).toBe(right);
  });

  it("keeps focus at the scroll boundary so Escape can return to the pane", () => {
    const { resized } = observeTabResize();
    const { list, resume, select, browse } = renderReorderable(180);
    resized();
    const right = screen.getByRole("button", { name: "Scroll tabs right" });
    right.focus();
    fireEvent.click(right);
    fireEvent.click(right);
    expect(list.scrollLeft).toBe(120);
    expect(right.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(right);
    fireEvent.click(right);
    expect(list.scrollLeft).toBe(120);
    fireEvent.keyDown(right, { key: "Escape" });
    fireEvent.keyUp(window, { key: "Escape" });
    expect(resume).toHaveBeenCalledOnce();
    expect(list.scrollLeft).toBe(0);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
  });

  it("returns focus to the selected title only when the focused scroll button disappears", () => {
    const { resized } = observeTabResize();
    const { resize, first_tab, task_tab } = renderReorderable(180);
    resized();
    screen.getByRole("button", { name: "Scroll tabs right" }).focus();
    resize(426);
    resized();
    expect(document.activeElement).toBe(first_tab);
    resize(180);
    resized();
    task_tab.focus();
    resize(426);
    resized();
    expect(document.activeElement).toBe(task_tab);
  });

  it("fits whole tabs between arrows and gives the controls back their space at the exact fit", () => {
    const { resized } = observeTabResize();
    const { list, resize } = renderReorderable(252);
    // Three expanded tabs still report a large scroll width when the window grows.
    Object.defineProperty(list, "scrollWidth", { value: 600 });
    let available = 303;
    Object.defineProperty(list.parentElement!, "clientWidth", { get: () => available });
    resized();
    expect(list.style.getPropertyValue("--tabs-in-view")).toBe("1");
    available = 304;
    resize(253);
    resized();
    expect(list.style.getPropertyValue("--tabs-in-view")).toBe("2");
    available = 425;
    resize(374);
    resized();
    expect(screen.getAllByRole("button", { name: /^Scroll tabs/ })).toHaveLength(2);
    available = 426;
    resize(375);
    resized();
    expect(screen.queryByRole("button", { name: /^Scroll tabs/ })).toBeNull();
    expect(list.hasAttribute("data-overflow")).toBe(false);
  });

  it("removes the scroll buttons when the last two titles fit as a compact pair", () => {
    const { resized } = observeTabResize();
    render(<TerminalTabs tabs={[first, last]} activeSessionKey={sessionKey(first)}
      attachment_states={new Map()} shellStates={new Map()}
      on_browse={vi.fn()} onSelect={vi.fn()} onClose={vi.fn()} />);
    const list = screen.getByRole("tablist");
    expect(list.style.getPropertyValue("--tab-min-width")).toBe("125px");
    let available = 252;
    Object.defineProperty(list.parentElement!, "clientWidth", { get: () => available });
    Object.defineProperties(list, {
      clientWidth: { get: () => available - 51 },
      scrollWidth: { value: 405 },
    });
    resized();
    screen.getByRole("button", { name: "Scroll tabs right" }).focus();
    available = 253;
    resized();
    expect(screen.queryByRole("button", { name: /^Scroll tabs/ })).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("tab", { selected: true }));
  });

  it("shows the entire next tab in one step when a tab fills the viewport", () => {
    const { resized } = observeTabResize();
    const { list, first_tab, task_tab, select, browse } = renderReorderable(100);
    // Each 100px tab is separated by a 3px gutter.
    Object.defineProperty(list, "scrollWidth", { value: 306 });
    for (const [index, tab] of [...list.children].entries()) {
      vi.mocked(tab.getBoundingClientRect).mockImplementation(() => new DOMRect(index * 103 - list.scrollLeft, 0, 100, 40));
    }
    resized();
    fireEvent.click(screen.getByRole("button", { name: "Scroll tabs right" }));
    expect(task_tab.parentElement!.getBoundingClientRect().right).toBe(100);
    fireEvent.click(screen.getByRole("button", { name: "Scroll tabs right" }));
    fireEvent.click(screen.getByRole("button", { name: "Scroll tabs left" }));
    expect(task_tab.parentElement!.getBoundingClientRect().left).toBe(0);
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
  });

  it("pans across oversized tabs without skipping any part of the strip or getting stuck", () => {
    const { resized } = observeTabResize();
    const { list, first_tab, select, browse, reorder } = renderReorderable(40);
    resized();
    const left = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs left" });
    const right = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs right" });
    const end = list.scrollWidth - list.clientWidth;
    // A step can stop at a tab edge before scrolling a full viewport.
    const max_steps = Math.ceil(list.scrollWidth / list.clientWidth) + list.childElementCount;
    for (const [button, direction, destination] of [[right, 1, end], [left, -1, 0]] as const) {
      for (let step = 0; step < max_steps && button.tabIndex === 0; step++) {
        const before = list.scrollLeft;
        fireEvent.click(button);
        fireEvent.scroll(list);
        const advance = (list.scrollLeft - before) * direction;
        expect(advance).toBeGreaterThan(0);
        expect(advance).toBeLessThanOrEqual(list.clientWidth);
      }
      expect(list.scrollLeft).toBe(destination);
      expect(button.getAttribute("aria-disabled")).toBe("true");
    }
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
    expect(reorder).not.toHaveBeenCalled();
  });

  it("scrolls to clipped tabs in both directions without selecting, browsing or reordering", () => {
    const { resized } = observeTabResize();
    const { list, first_tab, task_tab, last_tab, keys, select, browse, reorder } = renderReorderable(180);
    resized();
    const left = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs left" });
    const right = screen.getByRole<HTMLButtonElement>("button", { name: "Scroll tabs right" });
    const scroll = (button: HTMLButtonElement) => {
      fireEvent.click(button);
      fireEvent.scroll(list);
    };
    const bounds = list.getBoundingClientRect();
    expect(task_tab.parentElement!.getBoundingClientRect().right).toBeGreaterThan(bounds.right);
    scroll(right);
    expect(task_tab.parentElement!.getBoundingClientRect().right).toBeLessThanOrEqual(bounds.right);
    expect(left.getAttribute("aria-disabled")).toBeNull();
    if (right.tabIndex === 0) scroll(right);
    expect(last_tab.parentElement!.getBoundingClientRect().right).toBeLessThanOrEqual(bounds.right);
    expect(right.getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);

    scroll(left);
    expect(right.getAttribute("aria-disabled")).toBeNull();
    if (left.tabIndex === 0) scroll(left);
    expect(list.scrollLeft).toBe(0);
    expect(left.getAttribute("aria-disabled")).toBe("true");
    expect(keys()).toEqual(order);
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
    expect(reorder).not.toHaveBeenCalled();
  });

  it("rolls through whole tabs without moving focus or activating a saved tab", () => {
    const { resized } = observeTabResize();
    const { list, first_tab, task_tab, last_tab, keys, select, browse, reorder } = renderReorderable(100);
    resized();
    first_tab.focus();
    expect(fireEvent.wheel(first_tab, { deltaY: 120 })).toBe(false);
    expect(list.scrollLeft).toBe(100);
    fireEvent.scroll(list);
    expect(screen.getByRole("button", { name: "Scroll tabs left" }).getAttribute("aria-description"))
      .toBe("Active tab is to the left");
    fireEvent.wheel(task_tab, { deltaMode: WheelEvent.DOM_DELTA_LINE, deltaY: 3 });
    expect(list.scrollLeft).toBe(200);
    fireEvent.wheel(last_tab, { deltaY: 120 });
    expect(list.scrollLeft).toBe(200);
    fireEvent.wheel(last_tab, { deltaMode: WheelEvent.DOM_DELTA_PAGE, deltaY: -1 });
    expect(list.scrollLeft).toBe(100);
    fireEvent.wheel(task_tab, { deltaY: -120 });
    expect(list.scrollLeft).toBe(0);
    expect(document.activeElement).toBe(first_tab);
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);
    expect(keys()).toEqual(order);
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();
    expect(reorder).not.toHaveBeenCalled();
  });

  it("accumulates small vertical gestures and resets on pauses and reversals", () => {
    const { resized } = observeTabResize();
    const { list } = renderReorderable(100);
    resized();
    const move = (time: number, deltaY: number) => {
      const event = new WheelEvent("wheel", { deltaX: 2, deltaY, bubbles: true, cancelable: true });
      Object.defineProperty(event, "timeStamp", { value: time });
      fireEvent(list, event);
      expect(event.defaultPrevented).toBe(true);
    };
    move(10, 25);
    move(500, 20);
    expect(list.scrollLeft).toBe(0);
    move(530, 20);
    expect(list.scrollLeft).toBe(100);
    move(540, 20);
    move(550, -25);
    expect(list.scrollLeft).toBe(100);
    move(560, -15);
    expect(list.scrollLeft).toBe(0);
  });

  it("leaves horizontal and modified wheels, reordering and fitting strips alone", () => {
    const { resized } = observeTabResize();
    const { list, first_tab, resize } = renderReorderable(100);
    resized();
    for (const gesture of [{ deltaX: 120 }, { deltaX: -130 }, { ctrlKey: true }, { metaKey: true },
      { shiftKey: true }, { altKey: true }]) {
      expect(fireEvent.wheel(first_tab, { deltaY: 120, ...gesture })).toBe(true);
    }
    fireEvent.pointerDown(first_tab, pointer(30));
    fireEvent.pointerMove(first_tab, pointer(55));
    expect(list.dataset.dragging).toBe("true");
    expect(fireEvent.wheel(first_tab, { deltaY: 120 })).toBe(true);
    fireEvent.pointerCancel(first_tab, pointer(55));
    expect(list.scrollLeft).toBe(0);
    resize(300);
    resized();
    expect(fireEvent.wheel(first_tab, { deltaY: 120 })).toBe(true);
    expect(list.scrollLeft).toBe(0);
  });

  it("indicates the direction of the active tab only while it is fully hidden", () => {
    const { resized } = observeTabResize();
    const { list, show } = renderReorderable(180);
    resized();
    const left = screen.getByRole("button", { name: "Scroll tabs left" });
    const right = screen.getByRole("button", { name: "Scroll tabs right" });
    list.scrollLeft = 99;
    fireEvent.scroll(list);
    expect(left.getAttribute("aria-description")).toBeNull();
    list.scrollLeft = 100;
    fireEvent.scroll(list);
    expect(left.getAttribute("aria-description")).toBe("Active tab is to the left");
    show(sessionKey(last));
    expect(left.getAttribute("aria-description")).toBeNull();
    list.scrollLeft = 0;
    fireEvent.scroll(list);
    expect(right.getAttribute("aria-description")).toBe("Active tab is to the right");
    show(task_key);
    expect(right.getAttribute("aria-description")).toBeNull();
  });

  it("updates unseen counts without following the active tab or moving keyboard focus", () => {
    const { resized, disconnect } = observeTabResize();
    const { list, show, browse, select, first_tab } = renderReorderable(100);
    resized();
    const left = screen.getByRole("button", { name: "Scroll tabs left" });
    const right = screen.getByRole("button", { name: "Scroll tabs right" });
    right.focus();
    fireEvent.click(right);
    expect(list.scrollLeft).toBe(100);
    show(sessionKey(first), new Set([task_key, sessionKey(last)]));
    expect(list.scrollLeft).toBe(100);
    expect(document.activeElement).toBe(right);
    expect(disconnect).not.toHaveBeenCalled();
    expect(left.hasAttribute("data-unseen-output")).toBe(false);
    expect(left.getAttribute("aria-description")).toBe("Active tab is to the left");
    expect(right.hasAttribute("data-unseen-output")).toBe(true);
    expect(right.hasAttribute("data-active-offscreen")).toBe(false);
    expect(right.title).toBe("Scroll tabs right · 1 tab with unseen output");
    expect(right.getAttribute("aria-description")).toBe("1 tab with unseen output");

    fireEvent.click(right);
    expect(list.scrollLeft).toBe(200);
    expect(left.hasAttribute("data-unseen-output")).toBe(true);
    expect(left.hasAttribute("data-active-offscreen")).toBe(true);
    expect(left.getAttribute("aria-description")).toBe("Active tab is to the left · 1 tab with unseen output");
    expect(right.hasAttribute("data-unseen-output")).toBe(false);
    expect(screen.getByRole("tab", { selected: true })).toBe(first_tab);
    expect(screen.getByRole("status").textContent).toBe("");
    expect(select).not.toHaveBeenCalled();
    expect(browse).not.toHaveBeenCalled();

    show(sessionKey(last), new Set([sessionKey(first), task_key]));
    expect(left.getAttribute("aria-description")).toBe("2 tabs with unseen output");
    expect(left.hasAttribute("data-active-offscreen")).toBe(false);
    show(sessionKey(last), new Set());
    expect(left.hasAttribute("data-unseen-output")).toBe(false);
    expect(left.getAttribute("aria-description")).toBeNull();
    expect(left.title).toBe("Scroll tabs left");
  });

  it("counts fully hidden pinned tasks and shells on both sides, excluding partially visible tabs", () => {
    const { resized } = observeTabResize();
    const { list, show, resize } = renderReorderable(100, [task_key]);
    resized();
    show(sessionKey(first), new Set([task_key, sessionKey(last)]));
    const left = screen.getByRole("button", { name: "Scroll tabs left" });
    const right = screen.getByRole("button", { name: "Scroll tabs right" });
    expect(list.scrollLeft).toBe(100);
    expect(left.hasAttribute("data-unseen-output")).toBe(true);
    expect(right.hasAttribute("data-unseen-output")).toBe(true);
    list.scrollLeft = 99;
    fireEvent.scroll(list);
    expect(left.hasAttribute("data-unseen-output")).toBe(false);
    expect(right.hasAttribute("data-unseen-output")).toBe(true);
    list.scrollLeft = 101;
    fireEvent.scroll(list);
    expect(left.hasAttribute("data-unseen-output")).toBe(true);
    expect(right.hasAttribute("data-unseen-output")).toBe(false);
    resize(300);
    resized();
    expect(screen.queryByRole("button", { name: /^Scroll tabs/ })).toBeNull();
  });

  it("reveals the selected tab after the strip shrinks or becomes visible again", () => {
    const { resized, disconnect } = observeTabResize();
    const { list, show, resize, unmount } = renderReorderable(300);
    show(sessionKey(last));
    resize(175);
    resized();
    expect(list.scrollLeft).toBe(125);
    const selected = list.children[2];
    // Firefox clamps the offset when the connection label temporarily shrinks.
    let title_width = 89;
    Object.defineProperty(list, "scrollWidth", { get: () => 200 + title_width });
    vi.spyOn(selected, "getBoundingClientRect").mockImplementation(() =>
      new DOMRect(200 - list.scrollLeft, 0, title_width, 40));
    list.scrollLeft = 114;
    resized();
    title_width = 145;
    resized();
    expect(list.scrollLeft).toBe(170);
    list.scrollLeft = 0;
    resized();
    expect(list.scrollLeft).toBe(0);
    resize(0);
    resized();
    expect(list.scrollLeft).toBe(0);
    resize(175);
    resized();
    expect(list.scrollLeft).toBe(170);
    disconnect.mockClear();
    unmount();
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it("keeps a keyboard-moved background task in view without changing selection", () => {
    const { resized } = observeTabResize();
    const { task_tab, first_tab, list, select, resize } = renderReorderable(180);
    task_tab.focus();
    fireEvent.keyDown(task_tab, { key: "ArrowRight", shiftKey: true });
    expect(list.scrollLeft).toBe(120);
    resize(100);
    resized();
    expect(list.scrollLeft).toBe(200);
    expect(document.activeElement).toBe(task_tab);
    expect(first_tab.getAttribute("aria-selected")).toBe("true");
    expect(select).not.toHaveBeenCalled();
  });

  it("limits menu, keyboard and pointer moves to the focused tab's pin group", () => {
    const { first_tab, task_tab, last_tab, select, reorder, keys, list } =
      renderReorderable(300, [task_key, sessionKey(first)]);
    fireEvent.contextMenu(task_tab);
    const menu = within(screen.getByRole("menu", { name: "Actions for Build" }));
    expect(menu.getByRole<HTMLButtonElement>("menuitem", { name: "Move right" }).disabled).toBe(true);
    fireEvent.keyDown(menu.getByRole("menuitem", { name: "Move left" }), { key: "Escape" });
    fireEvent.keyUp(window, { key: "Escape" });
    fireEvent.keyDown(task_tab, { key: "ArrowRight", shiftKey: true });

    fireEvent.pointerDown(last_tab, pointer(250));
    fireEvent.pointerMove(last_tab, pointer(25));
    expect(list.querySelector("[data-drop-placement]")).toBeNull();
    fireEvent.pointerUp(last_tab, pointer(25));
    fireEvent.click(last_tab, { detail: 1 });
    expect(reorder).not.toHaveBeenCalled();
    expect(keys()).toEqual(order);

    fireEvent.pointerDown(task_tab, pointer(150));
    fireEvent.pointerMove(task_tab, pointer(25));
    expect(first_tab.parentElement?.getAttribute("data-drop-placement")).toBe("before");
    fireEvent.pointerUp(task_tab, pointer(25));
    fireEvent.click(task_tab, { detail: 1 });
    expect(keys()).toEqual([task_key, sessionKey(first), sessionKey(last)]);
    expect(reorder).toHaveBeenCalledExactlyOnceWith(task_key, sessionKey(first), "before");
    expect(select).not.toHaveBeenCalled();
  });

  it("marks a real insertion and commits a mixed-tab drop once without selecting", () => {
    const { first_tab, task_tab, select, reorder, keys } = renderReorderable();
    fireEvent.pointerDown(task_tab, pointer(150));
    fireEvent.pointerMove(task_tab, pointer(152));
    expect(task_tab.parentElement?.hasAttribute("data-dragging")).toBe(false);
    fireEvent.pointerMove(task_tab, pointer(25));
    expect(task_tab.parentElement?.hasAttribute("data-dragging")).toBe(true);
    expect(first_tab.parentElement?.getAttribute("data-drop-placement")).toBe("before");
    expect(reorder).not.toHaveBeenCalled();

    fireEvent.pointerUp(task_tab, pointer(25));
    fireEvent.click(task_tab, { detail: 1 });
    expect(reorder).toHaveBeenCalledExactlyOnceWith(task_key, sessionKey(first), "before");
    expect(keys()).toEqual([task_key, sessionKey(first), sessionKey(last)]);
    expect(select).not.toHaveBeenCalled();
    expect(first_tab.getAttribute("aria-selected")).toBe("true");
    expect(task_tab.parentElement?.hasAttribute("data-dragging")).toBe(false);
    expect(screen.getByRole("status").textContent).toBe("Build moved to tab 1 of 3");
  });

  it("reveals the active tab on plain Escape from a background title or close control", () => {
    const { list, task_tab, last_tab, resume, browse, select, close } = renderReorderable(130);
    for (const control of [task_tab, last_tab, screen.getByRole("button", { name: "Close last tab" })]) {
      control.focus();
      list.scrollLeft = 170;
      for (const flag of ["repeat", "isComposing", "shiftKey", "metaKey", "ctrlKey", "altKey"]) {
        expect(fireEvent.keyDown(control, { key: "Escape", [flag]: true })).toBe(true);
      }
      expect(list.scrollLeft).toBe(170);
      expect(fireEvent.keyDown(control, { key: "Escape" })).toBe(false);
      expect(list.scrollLeft).toBe(0);
      expect(fireEvent.keyDown(document.body, { key: "Escape", repeat: true })).toBe(false);
      fireEvent.keyUp(window, { key: "Escape" });
    }
    expect(resume).toHaveBeenCalledTimes(3);
    expect(browse).not.toHaveBeenCalled();
    expect(select).not.toHaveBeenCalled();
    expect(close).not.toHaveBeenCalled();
  });

  it("cancels a drag outside the strip or on Escape and keeps the next regular click", () => {
    const { first_tab, last_tab, select, reorder, keys, resume } = renderReorderable();
    fireEvent.pointerDown(last_tab, pointer(250));
    fireEvent.pointerMove(last_tab, pointer(25));
    fireEvent.pointerUp(last_tab, pointer(25, 80));
    fireEvent.click(last_tab, { detail: 1 });
    fireEvent.pointerDown(last_tab, pointer(250));
    fireEvent.pointerMove(last_tab, pointer(25));
    fireEvent.keyDown(last_tab, { key: "Escape" });
    expect(resume).not.toHaveBeenCalled();
    fireEvent.pointerUp(last_tab, pointer(25));
    fireEvent.click(last_tab, { detail: 1 });
    expect(keys()).toEqual(order);
    expect(reorder).not.toHaveBeenCalled();
    expect(select).not.toHaveBeenCalled();

    fireEvent.pointerDown(first_tab, pointer(25));
    fireEvent.pointerUp(first_tab, pointer(25));
    fireEvent.click(first_tab, { detail: 1 });
    expect(select).toHaveBeenCalledExactlyOnceWith(first);
  });

  it("scrolls the overflow edge during a drag and stops after pointer cancellation", () => {
    const { first_tab, list, select, reorder } = renderReorderable(180);
    let frame: FrameRequestCallback | undefined;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frame = callback; return 1; });
    const cancel = vi.fn();
    vi.stubGlobal("cancelAnimationFrame", cancel);
    fireEvent.pointerDown(first_tab, pointer(25));
    fireEvent.pointerMove(first_tab, pointer(176));
    expect(frame).toBeDefined();
    act(() => frame?.(0));
    expect(list.scrollLeft).toBeGreaterThan(0);
    fireEvent.pointerCancel(first_tab, pointer(176));
    expect(cancel).toHaveBeenCalledWith(1);
    expect(reorder).not.toHaveBeenCalled();
    expect(select).not.toHaveBeenCalled();
  });

  it("reorders a focused task and then uses its context menu while plain arrows browse without activation", () => {
    const { first_tab, task_tab, browse, select, reorder, keys } = renderReorderable();
    task_tab.focus();
    fireEvent.keyDown(task_tab, { key: "ArrowLeft", shiftKey: true });
    expect(reorder).toHaveBeenCalledExactlyOnceWith(task_key, sessionKey(first), "before");
    expect(document.activeElement).toBe(task_tab);
    expect(keys()).toEqual([task_key, sessionKey(first), sessionKey(last)]);
    expect(select).not.toHaveBeenCalled();

    fireEvent.contextMenu(task_tab);
    const menu = within(screen.getByRole("menu", { name: "Actions for Build" }));
    expect(menu.getByRole<HTMLButtonElement>("menuitem", { name: "Move left" }).disabled).toBe(true);
    const move_right = menu.getByRole("menuitem", { name: "Move right" });
    expect(document.activeElement).toBe(move_right);
    fireEvent.click(move_right);
    expect(reorder).toHaveBeenLastCalledWith(task_key, sessionKey(first), "after");
    expect(keys()).toEqual(order);
    expect(document.activeElement).toBe(task_tab);
    expect(select).not.toHaveBeenCalled();

    fireEvent.keyDown(task_tab, { key: "ArrowLeft" });
    expect(browse).toHaveBeenCalledExactlyOnceWith(sessionKey(first));
    expect(select).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(first_tab);
  });
});
