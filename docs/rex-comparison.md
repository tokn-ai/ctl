# Rex compared with ctl and ctmux

Both keep a shell running after its viewer disconnects. The biggest difference
is **what follows you to the next client**. In Rex, a project can be one
server session with several tabs, each containing panes. In ctmux, a shared
session corresponds to one split view. The desktop assembles several of
those sessions, possibly from different hosts, into its own tab strip.

That makes Rex a good fit for moving a project between devices and directing
agents from scripts. ctl brings together SSH routes, repeatable jobs,
forwarded ports and archived terminal output for each host.

This review covers the ctl checkout at `a8c1350c` and Superlogical's public
documentation, screenshots and release notes on 29 December 2026. The
[Mac 1.0.2 release](https://www.superlogical.com/rex/changelog) bundles Rex
Server 1.0.1. Features introduced in the
[Server 1.1 previews](https://www.superlogical.com/rex/changelog?platform=server)
are marked separately. The UI review uses Rex's published screenshots and
the ctmux desktop source. It does not measure speed or resource use.

**Implementation update.** The comparison below records the starting point.
Contract `1.5.29` added [daemon-owned OSC 7501](program-status.md).
Desktop workers can supplement program reports locally. The CLI and TUI
read the daemon records even if no desktop has been open. Contract `1.5.30`
adds [compact history and optional Zstandard](rex-wire.md#history-transfers-in-ctmux-1530).
Contract `1.5.31` adds [read-only event subscriptions](rex-wire.md#event-subscriptions-in-ctmux-1531).

Contract `1.5.32` adds [anchored moves, floating panes, detachment and undo](rex-panes.md).
The panes still belong to one view per session. Contract `1.5.33` adds
[read-only pane capture](rex-wire.md#pane-capture-in-ctmux-1533). Contract `1.5.34` adds
[one-shot input](ctmux-protocol.md#pane-input-in-1534). Scripts can use
[`ctl session` and `ctl pane`](../ctl/cli/README.md#sessions-and-panes)
on local and SSH targets.

## Architecture

Consider a project with an editor, tests and logs on a build machine. These
are two ways to arrange the same work.

```text
Rex server                              ctmuxd on the build machine
└─ session: payments                    ├─ session: payments-dev
   ├─ window: dev                       │  └─ view: editor | tests
   │  ├─ block: editor                  └─ session: payments-logs
   │  └─ block: tests                      └─ view: logs
   └─ window: logs
      └─ block: logs                    Desktop tabs on this device
                                        [payments-dev] [payments-logs] [local]
```

A second Rex client can open the project and find both windows. A second
ctmux client can attach to either session and see its pane layout. Tab order,
pins and which other hosts are open belong to the first desktop's
[workspace](ctmux-workspace.md). The closest match for a Rex window is a
[ctmux session and its view](ctmux-protocol.md#sessions-views-and-terminals).
See [Rex's object model](https://www.superlogical.com/rex/docs/what-is-rex).

| Question | Rex | ctl and ctmux |
| --- | --- | --- |
| Who runs the programs? | A [Rex server](https://www.superlogical.com/rex/docs/linux/server-modes) keeps processes, screens and history. It supports personal, shared-account and per-login deployments. | Per-user `ctmuxd` owns the pseudoterminals (PTYs) and layouts. [`ctl-taskd`](../README.md#managed-tasks) owns job records and background runs. Interactive jobs use ctmux PTYs. |
| How does the client display output? | Native apps use [libghostty](https://www.superlogical.com/rex/docs/what-is-rex). The [Go implementation](https://www.superlogical.com/rex/docs/security/post-quantum) exposes a [custom multiplexing protocol](https://www.superlogical.com/updates/rex-available-to-everyone). | The Rust daemon maintains [ctmux-avt](../ctmux/avt/README.md) state. [Tauri, React and xterm.js](../apps/desktop/package.json) present the desktop. The [TUI](../apps/tui/README.md) renders the same shared view inside another terminal. |
| How does a remote connection work? | Clients connect to Rex servers over [SSH or Tailscale](https://www.superlogical.com/rex/docs/linux/remote-access). Rex can join a tailnet directly. | Local clients use IPC. On Unix, [`ctld` reuses OpenSSH connections](ctl-protocol.md#remote-command). `ctl-agent multiplex` uses Yamux streams for terminals, tasks, UDP and file reads. Persistent shells require remote components. [Plain SSH, exec and SCP](../README.md#shells-commands-and-file-copies) work without them. |
| What if two clients attach? | A [block owner](https://www.superlogical.com/rex/docs/reference/api) resolves competing preferences such as size. Ownership grants no extra access rights. | [Separate leases](ctmux-protocol.md#attachment-leases) govern typing in each terminal and sizing the whole view. A read-only observer can watch without resizing another user's shell. |

The ctmux protocol also specifies [output flow control](ctmux-protocol.md#presentation-flow-control),
checkpoints and [incremental history](ctmux-protocol.md#incremental-history-in-1426).
A reconnect can continue after the last safely applied bytes or restore a
checkpoint. Background clients can accept coalesced redraws. The
[wire comparison](rex-wire.md) measures both Linux servers, including
read-only subscriptions. The [PTY and history comparison](rex-pty.md)
traces the same output through a full-screen program, a missed replay,
scrollback eviction and a cold restart. The [pane comparison](rex-panes.md) follows one
running job across layouts and tests what happens when the last pane leaves
a window, a user undoes a close, or the server restarts.

## What survives a restart

| Event | Rex | ctl and ctmux |
| --- | --- | --- |
| Quit the app or lose the connection | Reattach to live programs while the server keeps running. | The same PTYs keep running. Closing a desktop tab detaches it. The desktop remembers which tabs to reattach, subject to SSH availability. |
| Restart the session server or reboot | [Restore](https://www.superlogical.com/rex/docs/features/session-restore) sessions, tabs and panes. A trusted program report or detection rule can relaunch a program. Otherwise the pane opens a fresh shell in the saved directory. | [Recover](daemon-hotreload.md#recover-sessions-on-startup) IDs, layouts, directories and bounded styled history. Panes start fresh shells. An interrupted [interactive task](../ctmux/daemon/src/session/workspace.rs) gets a notice and needs an explicit rerun. |
| Upgrade running software | [Behavior depends on server mode](https://www.superlogical.com/rex/docs/linux/upgrading). Personal and account servers can keep the old executable running. Restarting a shared server ends its programs and restores the sessions. | Compatible builds support [`ctlup hotreload ctmuxd`](daemon-hotreload.md#reload-a-running-ctmuxd). PTYs and shells survive while clients reconnect. Linux and macOS keep the daemon PID. Windows changes the daemon PID and keeps a dedicated console host. |

For example, Rex can return to a Claude Code conversation with its hook and
trust rule. The program starts again with a fresh environment. A ctmux hot
reload can keep the original process and its environment alive. A machine
reboot ends the original process in both products.

## Features and daily workflows

| Goal | Rex | ctl and ctmux |
| --- | --- | --- |
| Run tests beside an editor | [`rex run`, `wait`, `capture` and `send`](https://www.superlogical.com/rex/docs/automate/shell-scripting) let a script start work, inspect a live pane and interact with it. `rex events` streams changes. | [`ctl pane split`](../ctl/cli/src/terminal.rs) can start a command beside a shell. Use `ctl exec` for a one-off result, or [`ctl task`](../README.md#managed-tasks) for named jobs, lifecycle controls and background logs. Use `ctl pane watch` for changes, `ctl pane capture` for rendered text and [`ctl pane send`](../ctmux/cli/README.md#send-pane-input) for explicit input by terminal ID. |
| Reach a service on a private host | [Forward a port](https://www.superlogical.com/rex/docs/reference/mac-actions) and use SSH or a tailnet to reach the Rex server. | Save several SSH methods and gateways per host, route through [OpenConnect, OpenVPN or Tailscale](../README.md#managed-vpn), and manage [TCP and UDP forwards](../README.md#managed-port-forwards). Tailscale here can supply the route for SSH. |
| Move a file or inspect a failure | [Drop a file or paste a screenshot](https://www.superlogical.com/rex) into a remote workflow. The server 1.1 preview adds browser and viewer blocks. | Open [source links at a line or column](../apps/desktop/README.md#visual-preview) on the originating host, preview Markdown and images, download the full file or transfer it with [`ctl scp`](../README.md#shells-commands-and-file-copies). |
| Work from another device | [Mac, iPhone and iPad apps, Windows beta](https://www.superlogical.com/rex/docs/installation). Linux and FreeBSD can host servers. | [Desktop](../apps/desktop/README.md) on macOS, Linux and Windows, plus a keyboard-driven TUI over local IPC or SSH. The checkout includes [Windows shell profiles and Local WSL](../README.md#windows-shells-and-local-wsl). |

## UI and navigation

Both offer a sidebar, tabs, keyboard splits, zoom and a command palette.
The difference is easiest to see when several jobs run at once.

- **Rex** puts hosts and their sessions in the sidebar. The
  [Mac screenshot](https://www.superlogical.com/ScreenshotMac.webp) shows the
  selected session's tabs across the top with program icons, labels,
  directories and activity. [Mac settings](https://www.superlogical.com/rex/docs/reference/mac-settings)
  let users move the tabs to any edge, hide them until hover, and choose
  which program states trigger notifications or Dock badges. The
  [session picker](https://www.superlogical.com/videos/every-machine/poster-wide.webp?v=dbf23cad1e)
  searches across machines. [Activity, floating panes and Quick Terminal](https://www.superlogical.com/rex/docs/reference/mac-actions)
  give users ways to check a blocked agent or open a temporary shell.
- **ctmux** puts [Sessions, Tasks, Ports and VPN](../apps/desktop/src/components/workspace/WorkspaceSidebar.tsx)
  in the sidebar. Its [dark workbench](../apps/desktop/src/App.css) uses
  [host colors](../apps/desktop/src/features/workspace/hostColor.ts) and short
  folder paths to distinguish similar tabs. Tabs can mix a local shell, a
  remote split view and a task. [Arrange pane…](../apps/desktop/README.md#arrange-running-panes)
  moves a shell into another layout on the same host, floats it above
  the grid or detaches it for all viewers.
  The [tab switcher](../apps/desktop/src/features/tabs/recentTabs.ts) uses
  recent order and context such as host, command and path. A tab can show a
  Codex approval shield, a Cargo progress ring or an htop CPU graph. The
  [desktop](../apps/desktop/README.md) also distinguishes an offline host,
  a detached session and a live pane where another client controls input.

When an agent needs approval, Rex lets you find it by activity across
sessions. When a forwarded port stops working, ctl lets you inspect the
[SSH route and connection state](connection-state.md) alongside the rule.

## Extensions and automation

| Extension point | Rex | ctl and ctmux |
| --- | --- | --- |
| User commands | [Lua actions](https://www.superlogical.com/rex/docs/customize/actions) can appear in the palette, accept a shortcut and run from the CLI. They can request [input or a choice](https://www.superlogical.com/rex/docs/customize/custom-ui). | Users remap built-in commands and [prefix shortcuts](ctmux-workspace.md#terminal-prefix-shortcuts) in `keybindings.json`. Reusable [task definitions](task-definitions.md) cover project commands. |
| Scripts and agents | [`rex api`](https://www.superlogical.com/rex/docs/automate/server-api) discovers methods and schemas on the connected server. [Lua scripts](https://www.superlogical.com/rex/docs/automate/lua-events) react to events. [Agent setup](https://www.superlogical.com/rex/docs/automate/agent-skill) installs skills and hooks. | [`ctl skill`](../README.md#agent-skills) exposes bundled instructions for hosts, sessions, tasks, ports and VPNs. The CLI, desktop and TUI share [typed Rust actions](action-api.md#implemented-coverage) with different command coverage. |
| Program activity | [OSC 7501](https://www.superlogical.com/rex/docs/build/program-status) lets any cooperating program report status, progress, reasons and nested records. Scripts can subscribe to [status events](https://www.superlogical.com/rex/docs/reference/events). | Trusted [TypeScript workers](../apps/desktop/src/features/terminal/extensions/README.md) interpret subscribed signals and bounded screen samples per pane. They can update indicators and unread state. The API grants no terminal input or Tauri commands. Adding a worker requires a desktop build. |
| New pane types and transports | **Server 1.1 preview** introduces [external block plugins, Lua terminal UIs and network plugins](https://www.superlogical.com/rex/changelog?platform=server). It also allows blocks from different hosts in one session. | The shared view contains terminal leaves and splits on one host. File previews are desktop UI. The [worker registry](../apps/desktop/src/features/terminal/extensions/workerFactory.ts) loads bundled activity observers, with no runtime loader for third-party panes or transports. |

The main extension difference is what an author can change. A Rex user can
define a palette action that asks for a project and opens its panes. A ctmux
activity worker can recognize a program and change its indicator. The worker
keeps that work off the UI thread, but still has standard browser worker
APIs. The current design assumes trusted, bundled code.

The repository also has a [ctream TypeScript SDK](../ctream/sdk/README.md).
It targets a display or window and works with screenshots and input events.
Rex's pane operations target a block ID and can read terminal text directly,
even when the corresponding tab is out of sight. With ctmux 1.5.33, scripts
can target a terminal ID and read its active screen even while detached.
They can include recent primary scrollback in the same request.

### OSC 7501 before and after the change

The following inputs were checked directly against the [Codex parser](../apps/desktop/src/features/terminal/extensions/codex/signals.ts)
and [worker runtime](../apps/desktop/src/features/terminal/extensions/workerRuntime.ts)
after removing terminal framing. The Rex column uses the
[published protocol semantics](https://www.superlogical.com/rex/docs/build/program-status).

| OSC 7501 payload | Rex meaning | ctmux desktop at `a8c1350c` | ctmux with `1.5.29` |
| --- | --- | --- | --- |
| `state=blocked:app=codex:kind=permission` | Codex requests approval | Approval indicator | Approval indicator |
| `state=blocked:app=terraform:kind=permission` | Terraform requests approval | No matching worker | Approval indicator |
| `state=working:app=codex:progress=65` | Codex reports 65% progress | Running indicator, percentage discarded | 65% progress |
| `state=working:app=codex:id=job/tests` | A named child job is working | Unmatched child ID | Child record and running indicator |

The current adapters also work without OSC 7501.
[Cargo](../apps/desktop/src/features/terminal/extensions/cargo/index.ts) reads
OSC `9;4` progress or build text. [htop](../apps/desktop/src/features/terminal/extensions/htop/index.ts)
reads CPU meters. Rex's [OSC 7577](https://www.superlogical.com/rex/docs/build/program-resume)
serves a separate purpose, describing how a program can restart. A status
report alone never authorizes a relaunch.

## Reading a live prompt

Use `ctmux state SESSION --json` for a status snapshot or
[`ctmux events SESSION --json`](program-status.md#watch-live-activity)
for ongoing activity. When a program requests input, use its terminal ID
with `ctmux capture-pane "$terminal_id" --lines 20` to inspect the current
prompt. A later capture may see newer text than the triggering event.

## Open questions for ctl

1. **Navigation between requests for input is deferred.** A future design
   needs to handle simultaneous approvals and replayed output. Opening
   history should produce no fresh alert.
2. **Decide what a project must share before adding new pane types.** A local
   named group can reopen tabs across hosts. Having another client discover
   the same ordered group requires shared membership and ownership rules.
   That choice affects desktop, CLI and TUI behavior and is independent of
   whether extensions use Lua or TypeScript.
