# ctmux PTY host

The Windows console owner runs in a private mode of the packaged `ctmuxd`
executable. It keeps the pseudoconsole and a set of original kernel handles for
each pane. The daemon reads and writes duplicated pipe handles directly and
waits on a duplicated child process handle. Only create, resize and close
operations use the private control pipes.

The host has no public endpoint or terminal parser. Its control pipes and
process handle pass to the replacement daemon together. The final controller
closing the request pipe ends the host and closes its remaining consoles.

Version 1 uses little-endian length-prefixed JSON on two private anonymous
pipes. A controller must check the inherited version before it can send
a command. Keep the v1 message fixtures compatible when changing daemon
launch policy. An unsupported host or checkpoint version aborts staging
while the old controller still owns the sessions.

The same native console implementation supports embedded callers without
starting a host process or advertising hotreload. The Windows listener
helper runs in the daemon and creates a second protected pipe instance
during a handoff.
