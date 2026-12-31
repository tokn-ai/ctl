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

1. Enter the SSH host, port and username. Choose password authentication or
   paste an OpenSSH private key and enter its passphrase if encrypted.
   Select **Windows host** for Windows OpenSSH running its default cmd.exe shell.
2. On first connection, compare the SHA-256 fingerprint with the one obtained
   from the host before tapping **Trust key**. Authentication waits for this
   check. The app rejects a changed host key. For a deliberate key rotation,
   verify the replacement independently and forget the saved connections for
   that host and port before reconnecting.
3. Open a session or create one. New sessions start at 80 × 24. Tap the title
   to choose a pane. Swipe horizontally between panes at the default zoom.

The device stores connection details, the authentication method and the
accepted public fingerprint. Passwords, passphrases and private keys stay in
memory for the connection. Pasting a key leaves the source clipboard under
the operating system's control. The app connects directly using Rust SSH.
It does not read desktop profiles, load an SSH agent, or install remote tools.

## Use a terminal

- Each attachment starts in **Watching**. Tap **Acquire** to request input.
  Type only after the server grants it. **Release** gives it up.
- If someone asks to acquire or borrow your input, **Allow** or **Decline**
  responds to that request. Continuing to type declines it. Once you allow a
  loan, **Reclaim** takes input back. The borrower's release or timeout also
  returns it. An ordinary keystroke never reclaims a loan.
- Tap the terminal to toggle the keyboard. Ctrl and Alt on the shortcut row
  apply to the next key. Swipe the row for Home, End and page keys. Use the
  paste button to send clipboard text. Multiline pastes ask for confirmation.
- Pinch to zoom and drag to pan. Double-tap or use the text-size button to
  toggle between larger text and fitting the columns. The local camera follows
  the cursor while typing. Keyboard changes, rotation and zoom leave the remote
  PTY and other viewers' layouts alone.
- Drag down above the live grid for history. Long-press a token or hold and
  drag to select a range, then tap **Copy**. Search works across soft wraps
  and requests older available rows. Choose **Live** to follow output again.
- Backgrounding closes the visible attachment. Returning to the app or
  reconnecting after a network interruption always starts in watch mode.
  Input carries the connection epoch and the observed input lease revision.
  Stale keystrokes cannot be replayed into the next turn.

## Build

The [CI workflow](../../.github/workflows/ci.yml) runs **Android APK** on
pull requests, pushes to `main` and manual runs. Download
`ctl-mobile-debug.apk` from the run's **Artifacts** section within seven
days. The APK includes ARM64 and x86-64 and uses the runner's debug signing
key. A build from a different runner may require uninstalling the previous
debug app first, which removes its saved connections.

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
