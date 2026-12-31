# ctlup

`ctlup install` adds a runtime bundle or desktop app. The first install sets
the account's default. `ctlup default` switches it, and `ctlup update` follows
the selected channel or version pin.
Use `--host` for a saved host and `--ssh` for an SSH address or alias. Each
profile stores installed payloads and cache files under its `ctlup/` directory.

```sh
cargo install --locked ctlup
ctlup init
```

`ctlup init` opens the setup wizard in a terminal. Bare `ctlup` opens the
same wizard on a fresh interactive profile and prints help otherwise. Use
`ctlup install` for scripted installs.

The wizard asks for a release channel and install folder before installing the
runtime. On Windows ARM64, it installs the desktop app. The default folder is
`~/.tokn/ctl`. For an alternate folder, set `CTL_DATA_DIR` to that folder
when using the installation. Use a short path on Unix so daemon socket paths
fit. Add the install folder's `bin` directory to `PATH` for runtime commands.

Use `ctlup default` to see which installed runtime and desktop builds the
account launches. `ctlup default nightly` or `ctlup default 0.2.0` switches the
public commands and desktop shortcut to the matching installed builds.

Run `ctlup install updater --channel nightly` or `--channel stable` to select
ctlup's own channel. Run `ctlup status updater` to see the selected build and
`ctlup update updater` to follow that channel.

On Linux, macOS and Windows, run `ctlup hotreload ctmuxd` after selecting
the desired runtime. Both builds must support hotreload. The new daemon
keeps the live terminal sessions and clients reconnect. Unix keeps the daemon
PID. Windows launches a replacement daemon and keeps the existing console
host. Windows daemons predating the host require a fresh start before they
can support hotreload.

Use `--local-wsl` on Windows to reload the Local WSL endpoint. Use `--socket PATH`
for a custom socket or pipe. Add `--json` for the verified build, daemon PID
and reload generation.

If both builds support workspace recovery and the daemon reports a recoverable
hotreload failure, an interactive terminal offers a recovery restart. It stops
running shells and foreground jobs and opens the saved workspace with fresh
shells. Type `restart` and press Enter to approve. `--json` and non-interactive
invocations return the hotreload error without prompting.

For installation layouts and release channels, see the
[component update guide](https://github.com/tokn-ai/ctl/blob/main/docs/component-updates.md).

On macOS, run `ctlup sign` to renew the active development runtime's `ctld`
signature from any directory. Use `ctlup sign --channel nightly` or
`ctlup sign --version BUILD_ID` to sign a retained desktop archive from the
local cache. Install the desired desktop first, for example with
`ctlup install app --channel nightly --ad-hoc`. Without an active local
development runtime, bare `ctlup sign` selects the active cached desktop.

On macOS, `install` and `update` verify published signatures and sign unsigned
builds with Developer ID by default. Use `ctlup install app --provision` for
local signing with an Apple Development identity and a matching Xcode profile.
`ctlup dev` uses the same provisioning flow for checkout builds. Follow the
Xcode setup instructions if prompted, then rerun the command.

Use `ctlup sign --provision --team` in a terminal to set up or change the Apple
Team, even before installing a build. Press Enter to keep the saved team when
prompted and `ctlup` will prepare the team's provisioning profile. To sign an
eligible cached desktop build, run `ctlup sign --provision` separately and use
`--channel` or `--version` to select a particular build. Pass `--ad-hoc` to
install or sign without Apple credentials. An ad hoc `ctld` cannot use the
protected Keychain or Touch ID. Updates reuse the installation's signing mode.
[Release signing guide](https://github.com/tokn-ai/ctl/blob/main/docs/ci-bundles.md#sign-a-ci-built-macos-desktop-release-locally)

Use `ctlup ctream install` and `ctlup ctream run` for the separate ctream
viewer. `ctlup ctream update` replaces the active selection, and
`ctlup ctream status` shows the installed paths under
`$CTL_DATA_DIR/ctlup/store/ctream/` (`~/.tokn/ctl/ctlup/store/ctream/` by default).
With `--json`, `build_id` gives the directory name and `id` gives the full
content identifier.
Run a fresh install after upgrading from the old `ctream/installs/` layout.
Pass `--from` with a ctream workflow ZIP for an offline install or update.
Run `ctlup dev --ctream` from a checkout to build and activate development tools.
Use `--agent-target` to include a freshly built remote agent.
