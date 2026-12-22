import type {
  ConnectionTarget,
  HostCatalogDocument,
  ManagedTask,
  SavedTaskDefinition,
  SessionSummary,
  SessionView,
  ShellStateSummary,
  TerminalHistoryRow,
  WorkspaceDocument,
  WorkspaceSidebarView,
} from "../src/lib/types";
import { hostFromTarget, hostTarget } from "../src/features/workspace/workspaceModel";

export const previewTargets: ConnectionTarget[] = [
  { kind: "local" },
  {
    kind: "ssh",
    host_id: "preview-dev",
    host_name: "Development server",
    destination: "dev-server",
    remote_info: { remote_id: "sample-dev", agent_version: "0.1.0", bundle: {
      app_version: "0.1.0", bundle_id: "f".repeat(64), git_revision: "abcdef12".repeat(5), target_triple: "x86_64-unknown-linux-musl",
    } },
  },
  {
    kind: "ssh",
    host_id: "preview-staging",
    host_name: "Staging server",
    destination: "staging",
    remote_info: { remote_id: "sample-staging", agent_version: "0.1.0" },
  },
];

export const previewSessions: SessionSummary[] = [
  ["local-shell", "zsh", 0],
  ["local-tests", "cargo test", 0],
  ["dev-shell", "api", 1],
  ["dev-worker", "worker", 1],
  ["staging-shell", "deploy", 2],
].map(([session_id, name, host_index]) => ({
  session_id: String(session_id),
  name: String(name),
  target: previewTargets[Number(host_index)],
  status: "running",
  next_sequence: "0",
  terminal_size: { columns: 112, rows: 30, pixel_width: null, pixel_height: null },
}));

const split_session = previewSessions[0];
const split_canvas_size = { ...split_session.terminal_size, columns: 80, rows: 24 };
const split_panes = [
  { terminal_id: "preview-shell", name: split_session.name, left: 0, columns: 40 },
  { terminal_id: "preview-build-log", name: "Build log", left: 41, columns: 39 },
];

export const previewSplitView: SessionView = {
  session_id: split_session.session_id,
  session_name: split_session.name,
  view_id: "preview-split-view",
  revision: "1",
  canvas_size: split_canvas_size,
  zoomed_terminal_id: null,
  panes: split_panes.map(({ terminal_id, left, columns }) => ({
    terminal_id, left, columns, top: 0, rows: split_canvas_size.rows,
  })),
  layout: {
    kind: "split",
    axis: "horizontal",
    children: split_panes.map(({ terminal_id }) => ({ kind: "terminal", terminal_id })),
  },
  terminals: split_panes.map(({ terminal_id, name, columns }) => ({
    terminal_id, name, next_sequence: "0", terminal_size: { ...split_canvas_size, columns },
  })),
};

const retained_find_matches = new Map([
  [3, "cache miss: dependency fingerprint"],
  [22, "cache miss: manifest digest"],
  [42, "cache miss: bundled icon"],
]);

export function previewFindContent(secondary: boolean): { screen: string; rows: TerminalHistoryRow[] } {
  const rows = Array.from({ length: 60 }, (_, index): TerminalHistoryRow => {
    const match = secondary ? retained_find_matches.get(index) : undefined;
    return match ? {
      text: match,
      wrapped: false,
      styles: [{ start: 0, length: "cache miss".length, style: { bold: true, foreground: { kind: "indexed", index: 11 } } }],
    } : {
      text: `${secondary ? "Build step" : "Workspace check"} ${index + 1}: ok`,
      wrapped: false,
    };
  });
  const screen = secondary
    ? "\x1b[36mBuild log · restored history\x1b[0m\r\n\x1b[33mcache miss\x1b[0m: asset index fallback\r\n"
    : "\x1b[36mWorkspace shell\x1b[0m\r\n\x1b[33mcache miss\x1b[0m: shell fallback\r\n";
  return { screen, rows };
}

export function previewShell(session: SessionSummary): ShellStateSummary {
  const local = session.target.kind === "local";
  const cwd = local ? "/Users/developer/Projects/ctl" : "/home/developer/services/api";
  return {
    shell_type: "zsh",
    cwd,
    cwd_display: local ? "~/Projects/ctl" : "~/services/api",
    running_command: session.session_id === "local-tests" ? "cargo test --workspace" : null,
    prompt_phase: session.session_id === "local-tests" ? "running" : "at_prompt",
    tui_hint: "inline",
    revision: "1",
    observed_sequence: "0",
  };
}

export const previewDefinitions: SavedTaskDefinition[] = [
  {
    definition_id: "preview-web",
    revision: "1",
    definition: { name: "Web development", program: "pnpm", arguments: ["dev"], working_directory: "/Users/developer/Projects/ctl/apps/desktop", execution_mode: "background" },
  },
  {
    definition_id: "preview-tests",
    revision: "1",
    definition: { name: "Rust test suite", program: "cargo", arguments: ["test", "--workspace"], working_directory: "/Users/developer/Projects/ctl", execution_mode: "background" },
  },
  {
    definition_id: "preview-check",
    revision: "1",
    definition: { name: "Type check", program: "pnpm", arguments: ["check"], working_directory: "/Users/developer/Projects/ctl/apps/desktop", execution_mode: "background" },
  },
];

export const previewTasks: ManagedTask[] = previewDefinitions.map((saved, index) => {
  const run = {
    run_id: `preview-run-${index}`,
    state: index === 0 ? "running" as const : "completed" as const,
    started_at_ms: 1790000000000,
    ended_at_ms: index === 0 ? null : 1790000006200,
    exit_code: index === 0 ? null : 0,
    definition: saved.definition,
  };
  return {
    task_id: `preview-task-${index}`,
    definition: saved.definition,
    desired_state: index === 0 ? "running" : "stopped",
    active_run: index === 0 ? run : null,
    last_run: index === 0 ? null : run,
  };
});

export function previewHostCatalog(): HostCatalogDocument {
  return {
    schema_version: 1,
    ssh_gateways: [],
    hosts: previewTargets.filter((target) => target.kind === "ssh").map((target) => {
      const host = hostFromTarget(target);
      if (host.host_id === "preview-dev") {
        host.connection_methods[0].name = "SSH config";
        host.connection_methods.push({
          method_id: "lan", name: "Office network",
          target: { kind: "ssh", destination: "dev-lan", hostname: "192.0.2.10", user: "developer" },
        });
      }
      return host;
    }),
  };
}

/** Match both the restored workspace and the sessions returned by the mock daemon. */
export function routeDevelopmentSessions(hosts: HostCatalogDocument, sessions: SessionSummary[], connection_id: string) {
  const host = hosts.hosts.find((item) => item.host_id === "preview-dev")!;
  const method = host.connection_methods.find((item) => item.method_id === host.preferred_method_id)!;
  method.name = "SSH";
  method.target.gateway_route = [{ vpn_connection_id: connection_id }];
  const target = hostTarget(host, hosts.ssh_gateways, method.method_id, hosts.hosts);
  for (const session of sessions) {
    if (session.target.kind === "ssh" && session.target.host_id === host.host_id) session.target = target;
  }
}

export function previewWorkspace(view: WorkspaceSidebarView, show_staging_tab = false): WorkspaceDocument {
  const session_refs = previewSessions.map((session) => ({
    kind: "session" as const,
    host_id: session.target.kind === "local" ? "local" : session.target.host_id!,
    session_id: session.session_id,
  }));
  return {
    schema_version: 10,
    attached_tabs: view === "tasks" ? [] : [{ host_id: "local", session_id: split_session.session_id, resize_with_window: false }],
    host_identities: previewTargets.flatMap((target) => target.kind === "ssh" && target.remote_info
      ? [{ host_id: target.host_id!, remote_info: target.remote_info }] : []),
    workspace_id: "sample-workspace",
    sidebar_view: view,
    sessions: previewSessions.map((session, index) => ({
      ...session_refs[index],
      name: session.name,
      last_known_cwd: previewShell(session).cwd,
      last_known_cwd_display: previewShell(session).cwd_display ?? null,
    })),
    tabs: [
      session_refs[0],
      session_refs[2],
      ...(show_staging_tab ? [session_refs[4]] : []),
      { kind: "task", host_id: "local", task_id: "preview-task-0" },
    ],
    active_tab: view === "tasks" ? { kind: "task", host_id: "local", task_id: "preview-task-0" } : session_refs[0],
    task_definition_scope: { kind: "global" },
    task_references: previewTasks.map((task, index) => ({
      host_id: "local",
      task_id: task.task_id,
      definition_id: previewDefinitions[index].definition_id,
      definition_scope: { kind: "global" },
      applied_revision: "1",
      is_default: true,
    })),
    port_forwards: [
      { forward_id: "preview-api", host_id: "preview-dev", name: "API server", bind_address: "127.0.0.1", local_port: 8080, remote_host: "127.0.0.1", remote_port: 8080, enabled: true },
      { forward_id: "preview-db", host_id: "preview-dev", name: "PostgreSQL", bind_address: "127.0.0.1", local_port: 5432, remote_host: "127.0.0.1", remote_port: 5432, enabled: true },
      { forward_id: "preview-metrics", host_id: "preview-staging", name: "Metrics", bind_address: "127.0.0.1", local_port: 9090, remote_host: "127.0.0.1", remote_port: 9090, enabled: false },
    ],
  };
}

export function previewOutput(session: SessionSummary): string {
  if (session.session_id === "local-tests") {
    return "\x1b[32m   Compiling\x1b[0m ctl v0.1.0\r\n\x1b[32m    Finished\x1b[0m test profile in 2.48s\r\n\r\nrunning 128 tests\r\ntest attachment::reconnect_preserves_scrollback ... \x1b[32mok\x1b[0m\r\ntest workspace::restores_open_tabs ... \x1b[32mok\x1b[0m\r\ntest forwarding::resumes_after_reconnect ... \x1b[32mok\x1b[0m\r\n\r\n\x1b[32mtest result: ok.\x1b[0m 128 passed; 0 failed\r\n";
  }
  const host = session.target.kind === "local" ? "macbook" : session.target.destination;
  const cwd = previewShell(session).cwd_display;
  return [
    "\x1b[90mSample workspace · browser preview\x1b[0m",
    "",
    `\x1b[36m${cwd}\x1b[0m \x1b[90mon\x1b[0m \x1b[35mmain\x1b[0m`,
    "\x1b[32m❯\x1b[0m git status --short",
    " \x1b[33mM\x1b[0m apps/desktop/src/App.css",
    " \x1b[33mM\x1b[0m apps/desktop/src/components/sessions/SessionSidebar.tsx",
    " \x1b[33mM\x1b[0m apps/desktop/src/components/tabs/TerminalTabs.tsx",
    "",
    `\x1b[36m${cwd}\x1b[0m \x1b[90mon\x1b[0m \x1b[35mmain\x1b[0m`,
    "\x1b[32m❯\x1b[0m cargo check --workspace",
    "\x1b[32m    Checking\x1b[0m ctmux-protocol v0.1.0",
    "\x1b[32m    Checking\x1b[0m ctld v0.1.0",
    "\x1b[32m    Checking\x1b[0m ctmux-app v0.1.0",
    "\x1b[32m    Finished\x1b[0m dev profile [unoptimized + debuginfo] in 1.42s",
    "",
    `\x1b[36m${cwd}\x1b[0m \x1b[90mon\x1b[0m \x1b[35mmain\x1b[0m \x1b[90m· ${host}\x1b[0m`,
    "\x1b[32m❯\x1b[0m ",
  ].join("\r\n");
}
