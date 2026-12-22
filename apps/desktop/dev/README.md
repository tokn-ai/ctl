# Browser visual preview

From the repository root, run `pnpm desktop:preview` and open
`/preview.html` at the URL Vite prints. Each launch selects an available port.

This renders the real application and xterm components with a sample workspace
using the official Tauri IPC and window mocks. It creates no shell processes,
SSH connections, port forwards, or files. Changes only affect memory and reset
on reload. Terminal typing echoes input; it does not execute commands.

Use `?view=tasks`, `?view=ports`, or `?view=vpn` to open the corresponding sidebar directly.
Use `?workbench=orientation` to show saved tabs with the same working directory
on the Development and Staging servers, alongside the live local shell.
On Development server, open the `api` tab's context menu and choose
**Rename Session**. The name `worker` already belongs to another session on
that host. Renames and their validation stay in the sample workspace.
Use `?workbench=notifications` to open a split local session with a truncated
history warning on its **Build log** pane. Open **Notifications** and choose
**Show pane** on **Earlier output unavailable** to focus the affected pane.
Use `?workbench=find` and search for `cache miss` in either pane. The shell has
one match and **Build log** has four, including three in retained scrollback.
To append another result while Find is open, dispatch
`window.dispatchEvent(new Event("ctmux-preview:append-find-output"))`.
To preview **Latest output** and **New output**, scroll the Build log away from
the bottom and append a batch with this event:

```js
window.dispatchEvent(new CustomEvent("ctmux-preview:append-find-output", { detail: "latest" }));
```

### Port forwarding

Open `?view=ports`. Development server starts with **API server** and **PostgreSQL**
active. Its CLI listener forwards TCP 16379 to Redis on 6379. Stop it and refresh
to see it disappear without changing the saved rules. **Metrics** on Staging
server starts stopped.

Create a forward on Development server with the TCP 5173 listener. Try TCP 3000
to see a simulated conflict. UDP 3000 is free. TCP and UDP listeners on 5353
can run separately, while **Any** needs both bindings. All endpoints, listeners
and SSH state are simulated in memory.

- `?view=ports&ports=empty` starts without saved rules or CLI listeners.
- `?view=ports&ports=recovery` fails the first start of **PostgreSQL** and the
  first stop of **API server**. Both succeed on retry. **Metrics** waits for
  SSH until you connect Staging server.
- `?view=ports&ports=offline` fails the initial Development server status check.
  Retry to recover its running listeners.
- `?view=ports&ports=windows` makes Staging server a Windows SSH host for
  manual TCP forwarding.

### VPN

The VPN preview uses sample connections and simulated status; it never starts a container
or saves credentials to disk. Use `?view=vpn&vpn=overview` to compare a connected profile, a shared VPN, an idle OpenVPN profile and a pending Tailscale sign-in. Add `&vpn=connected` for a saved connection or
`&vpn=external` for a CLI connection, including when previewing another sidebar
view to check the VPN activity indicator. Use `&vpn=tailscale-sign-in` for browser
sign-in pending, `&vpn=tailscale-connected` for an authenticated tailnet, or
`&vpn=legacy` to inspect provider capability warnings. The preview's **Sign in**
button simulates a successful login in memory without opening a browser or
contacting Tailscale. Disconnect and reconnect keep that simulated identity.

Use `?view=vpn&vpn=routes` to inspect **Office** with the Development server’s
SSH method, its **api** tab, and the **API server** and **PostgreSQL** forwards.
Switch **Research** on and off again to see a proxy kept running by another daemon.
**Tailnet** awaits sign-in, while **Studio** and **Product engineering network**
are idle OpenVPN profiles. Use `?view=vpn&vpn=offline` for an unavailable engine
with Office’s last known state. Status polls retain the warning until a full
refresh, such as **Retry VPN check** or refocusing the preview. Use `?view=vpn&vpn=empty`
to start without profiles.

Use `?view=vpn&vpn=release` to turn **Office** off while its proxy stays up
for 15 seconds. The switch and activity dot should stay off through cleanup.
Select **Office** to inspect the endpoint or turn the switch back on before expiry
to reuse the running container.

Add a new Tailscale connection to preview enrollment before saving. It starts,
simulates browser sign-in, displays the sample account and tailnet, and only
adds the profile to the list after **Save connection**. The optional `enrollment`
query parameter holds useful states: `starting`, `waiting`, `browser-error`, or
`failure`. For example, `?view=vpn&enrollment=waiting` keeps the browser sign-in
step visible, with an **Open browser** retry. All enrollment state is in memory;
Cancel removes the draft and never touches a real container or account.
The Tasks variant also selects the sample web-development task and its output.
The normal `index.html` entry and production build do not import these fixtures.

### About

Open **About ctmux** from the rail’s **Settings** menu or command palette.
Under **Machines**, the local development build stays pinned on **Sync**.
Use **Check installation** on Development server to see an older stable build, then **Sync**
to follow its channel. Staging server starts without an active runtime. Use
**Install from…** to choose a source, then check the installed build in its row.

Expand service details to inspect sample versions. Each daemon has its own **Restart** action, while
remote ctl-agent rows offer **Reconnect**. These confirmations and completion
states only change memory. Restarting ctl-taskd is refused while sample tasks are
running; stop the task in the Tasks view to try a successful restart.
**Stored and included builds** lists fictional app archives and a stored local build.
Local installations update the sample inventory. Add `?about=partial` to
show one unavailable component and a failed SSH check on Staging server, or
`?about=restart-error` to exercise a failed restart and subsequent refresh.
Use `?vpn=multiple` to include active VPNs in the ctld restart confirmation.
Use `?about=legacy` to compare **Build not reported** and **Build unverified**.
Native transport reconnection and scoped session reset events require the native
app; the preview does not claim to validate those operations.

The preview covers navigation, dialogs, task editing, lease controls, tab
switching, port toggles, and status-bar statistics. Statistics use fictional
samples with a 1 MiB retained history total to exercise the downloaded/full
display; they do not measure a real connection. Remote installation and real connection recovery
require the native app. Sample command output demonstrates the visual layout;
it is not a validation result from this checkout.
