# ctl mobile

A Flutter client for persistent ctmux terminals. Android uses a Flutter texture
backed by a native surface. iOS uses a platform view backed by a Metal layer.
Both give the Rust renderer a surface to draw into directly. The desktop app
continues to use xterm.js.

## Connect

Use an SSH host with `ctl-agent` and its ctmux companions already installed.
The client opens the fixed `ctl-agent connect --identity` service on an SSH
exec channel. It checks the agent identity again on subsequent channels in
the same connection. No new server or protocol version is required.

1. Enter the SSH host, port and username. Choose **Password** or paste an
   OpenSSH private key under **SSH key** and enter its passphrase if encrypted.
   To sign in with this phone next time, select **Set up device key** before
   tapping **Connect**. For Windows OpenSSH running its default cmd.exe shell,
   select **Windows host** and use manual key setup below.
2. On first connection, compare the SHA-256 fingerprint with the one obtained
   from the host before tapping **Trust key**. Authentication waits for this
   check. The app rejects a changed host key. For a deliberate key rotation,
   verify the replacement independently and forget the saved connections for
   that host and port before reconnecting.
3. If you selected setup, check the account and tap **Add key** to authorize
   this device. **Skip** opens the session list with your original login.
4. Open a session or create one. New sessions start at 80 × 24. Tap the title
   to choose a pane. Swipe horizontally between panes at the default zoom.

### Device keys

The app generates a P-256 SSH key in Android Keystore or the iOS Keychain,
using the Secure Enclave on supported Apple devices. Each key belongs to one
hostname, port, username and trusted host fingerprint. The platform signs
login requests locally. Preferences hold the connection details, login method
and host fingerprint. Passwords, passphrases and pasted private keys stay in
memory for the connection. Pasting leaves the original clipboard under the
operating system's control.

On POSIX hosts, **Add key** performs the equivalent of `ssh-copy-id` over the
authenticated SSH connection. It sends only the public key to a fixed shell
command that appends it to `~/.ssh/authorized_keys`. Existing keys and their
restrictions are preserved. The app opens a separate connection with the
device key, checks the same host and agent, and lists sessions before saving
**Device key** as the login method. If verification fails, you can continue
with the original login. Retrying setup reuses the same key.

For manual setup, select **Device key** and tap **Create & copy public key**.
Verify the host fingerprint, then add the copied line to the account's
authorized keys through a trusted connection and tap **Connect**. This also
works for hosts where password login is disabled. Windows hosts use this
manual path so you can select the correct file for the account.

To revoke access, use **Copy public key** to identify the exact line to
remove on the server. **Forget host** deletes the local key and profile.
It leaves the server's authorized keys unchanged. If the device key is lost,
sign in another way and repeat setup.

## Use a terminal

- Each attachment starts in **Watching**. Tap **Acquire** to request input.
  Type only after the server grants it. **Release** gives it up.
- If someone asks to acquire or borrow your input, **Allow** or **Decline**
  responds to that request. Continuing to type declines it. Once you allow a
  loan, **Reclaim** takes input back. The borrower's release or timeout also
  returns it. An ordinary keystroke never reclaims a loan.
- Tap the terminal to toggle the keyboard. You can switch to a Chinese IME
  such as Pinyin using the keyboard's language control. During composition,
  the candidate stays local until you commit it. Autocorrect and personalized
  keyboard learning are disabled. Ctrl and Alt on the shortcut row apply to
  the next key. Swipe the row for Home, End and page keys. Use the paste button
  to send clipboard text. Multiline pastes ask for confirmation.
- Pinch to zoom and drag to pan. Double-tap or use the text-size button to
  toggle between larger text and fitting the columns. The local camera follows
  the cursor while typing. Keyboard changes, rotation and zoom leave the remote
  PTY and other viewers' layouts alone.
- Drag down above the live grid for history. Long-press a token or hold and
  drag to select a range, then tap **Copy**. Search works across soft wraps
  and requests older available rows. Choose **Live** to follow output again.
- Switching apps keeps the same viewer, zoom, history position and input lease
  while the connection stays live. An input handoff still takes effect while
  you are away. If the OS suspends the client long enough for the connection
  to expire, or the network drops, reconnecting starts in **Watching**.
  Input carries the connection epoch and lease revision to reject stale input.

### Android background sessions

Opening a terminal starts a foreground service so Android can keep sending
heartbeats while you use other apps. Allow notifications to see **SSH terminal
connected** and return to the terminal with a tap.

For a session that needs to stay active with the screen off, choose **Terminal
options → Acquire wake lock** or use the notification action. This keeps the
CPU awake and uses extra battery. The display can still sleep. Choose **Release
wake lock** in either place to turn it off. Closing the terminal or losing the
connection stops the service and releases the lock. Android power management
and network conditions can still interrupt a session.

## Build

The [CI workflow](../../.github/workflows/ci.yml) runs **Android APK** on
pull requests, pushes to `main` and manual runs. Download the APK from the
run's **Artifacts** section within seven days. Both variants support ARM64
and x86-64.

- **ctl CI** (`ctl-mobile-debug.apk`) uses a persistent signing key. Install
  newer builds over the existing app to retain saved hosts and device keys.
  The CI workflow run number is the Android version code.
- **ctl Preview** (`ctl-mobile-preview.apk`) is built for fork pull requests
  and runs without the signing secret. It uses a temporary key and a separate
  application ID. It may require reinstallation and cannot update **ctl CI**.

Earlier builds used a different signing key on each runner. **ctl CI**
installs alongside the old **ctl** app. Sign in and set up a new device
key in **ctl CI** once. Check the new login before removing the old key
from the host or uninstalling the old app.

For maintainers, the Actions secret `CTL_ANDROID_CI_KEYSTORE` holds the
base64-encoded bytes of a dedicated Android debug keystore with alias
`androiddebugkey` and the standard debug password `android`. Only the signing
step receives the keystore. Keep a private backup separate from release
signing keys. Replacing the key breaks updates for installed CI builds.

Use the workspace Rust toolchain (see [rust-toolchain.toml](../../rust-toolchain.toml)),
Bun and Flutter with Dart 3.14. The Android build was exercised with Flutter
3.50.4, JDK 17, the Android SDK and NDK 29.0.14206865. Gradle and Xcode invoke
[tool/build-rust.mts](tool/build-rust.mts) to build the Rust library for the
selected architectures. Run the following from the repository root.

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cd apps/mobile
flutter pub get --enforce-lockfile
flutter build apk --debug --no-pub --target-platform android-arm64,android-x64
flutter run
```

For an APK that also includes 32-bit ARM, install the Rust target
`armv7-linux-androideabi` and include `android-arm` in the platform list.
The build script defaults to `target/mobile/cargo` for Rust output. Set
`CARGO_TARGET_DIR` to override it.

### iOS

Building and testing on iOS requires macOS and Xcode. The deployment target
is iOS 15. Install the device target and the simulator target for your Mac.
Run the following on Apple Silicon from the repository root.

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
cd apps/mobile
flutter pub get
flutter build ios --simulator
```

Use `x86_64-apple-ios` for an Intel simulator. Open `ios/Runner.xcworkspace`
to select a development team for device signing. The Xcode build phase links
the static archive and exports the bridge entry points for Dart.

## Architecture and tests

[ctmux-terminal](../../ctmux/terminal) is the common attachment, VT model,
history and selection code used by the TUI and mobile. It applies PTY events
in order. The mobile runtime publishes only the most recent frame to the GPU
worker. The bridge carries commands and state such as ownership and selection.
[ctmux-renderer](../../ctmux/renderer) consumes cells and a local viewport.
Its winit example exercises the same renderer without Flutter or SSH.

From the repository root, run the native tests and optional GPU checks.

```sh
cargo test --locked -p ctl-mobile -p ctmux-terminal -p ctmux-renderer -p ctmux-tui
cargo test --locked -p ctmux-renderer --test gpu -- --ignored
cargo run --locked -p ctmux-renderer --example terminal
```

The mobile integration tests use an ephemeral loopback SSH server, a real
ctl-agent relay and an isolated ctmuxd with a controlled echo session on Unix.
The GPU test needs a graphics adapter or a software Vulkan driver. The example
accepts a raw ANSI recording as its first argument.

From `apps/mobile`, check the UI and regenerate bindings after editing the
public Rust API. Generated files are checked in.

```sh
flutter analyze
flutter test
cargo install flutter_rust_bridge_codegen --version 2.13.0 --locked
flutter_rust_bridge_codegen generate
cargo fmt -p ctl-mobile
```
