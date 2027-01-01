# ctmux-terminal

The shared terminal state for the TUI and graphical viewers. A `Pane` consumes
an authenticated stream from a `Transport`, applies ordered attachment events,
and keeps the emulator at the remote PTY size. Use `Model` alone for offline
playback. `CopyMode` freezes a selection or search while output continues.

The optional `local` feature enables local daemon discovery and startup.
Remote viewers supply their own duplex transport.
