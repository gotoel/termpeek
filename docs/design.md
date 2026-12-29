# Design notes

How the features are meant to work, and why. Code comments refer to these sections by name.

## Layouts and themes

- **Layout** (Classic, Editor, Native, Rail) and **theme** (colors) are independent. Any theme works with
  any layout, and both apply without a restart.
- **Panels do not know where they are mounted.** Session tree, files, transfers, tunnels, terminal
  grid, tab strip, connection info and status items are self-contained. A layout is one file in
  `frontend/src/layouts/` that arranges them and adds its own chrome. No feature logic lives there.
  Switching layout never disconnects a session or loses scrollback.
- **Themes are data.** `frontend/src/theme/` defines the token names; a theme assigns values and
  declares `dark` or `light`. Corner radii, tab shape and density belong to the layout.
- Every theme must pass an automated contrast test (4.5:1 for text, including the 16 ANSI colors).
- The settings button is always in the bottom-right corner, in every layout.
- Fonts are bundled files or fonts installed on the system, never loaded from a URL.
- **Few default shortcuts.** Only the core that terminals agree on is bound. Ctrl+letter, Alt+letter
  and Alt+arrow are never bound by default, because shells and desktops use them. A MobaXterm preset
  is available.

## Terminal and tabs

- xterm.js per pane, WebGL renderer with a DOM fallback, `TERM=xterm-256color`.
- A dropped connection leaves the tab in place with a Reconnect action. Termpeek does not loop
  through automatic reconnects with saved passwords.
- Tabs are restored at start and connect when first looked at. Terminal contents are not saved.

## Split panes

- Each tab holds a binary tree: `Split { dir, ratio, a, b } | Leaf { paneId }`.
- A new pane on the same server opens a channel on the existing connection, so there is no second
  sign-in.
- "Type in all panes" sends input to every pane of the tab. It is clearly marked and never on by
  default.

## Files and folder tracking

- The panel belongs to the focused pane's connection.
- **Following the terminal** uses OSC 7. After sign-in Termpeek sends one line that makes the prompt
  report its folder (bash `PROMPT_COMMAND`, zsh `precmd`, fish event). The line is filtered out of
  the output and kept out of history. Browsing by hand pauses following for that pane.
- Inside `sudo -i`, `su` or a nested ssh the reported folder may be unreachable over SFTP. It is
  shown as unreachable and not retried in a loop.
- Double-clicking a text file downloads it to a private temporary folder and opens it in the
  system's editor. Each save asks before uploading, and warns if the file changed on the server.

## Jump hosts

- A session's `jump` is an ordered list of other sessions. Each hop is a full SSH connection through
  a `direct-tcpip` channel of the previous one, so a jump host never sees the credentials of the
  next. Every hop verifies its own host key.

## Port forwarding

- Local (`-L`), remote (`-R`, connecting only to the configured target) and dynamic (`-D`, SOCKS5
  without authentication, CONNECT only). Binding beyond 127.0.0.1 is an explicit choice per tunnel.

## Authentication

- ssh-agent (Unix socket or the Windows OpenSSH pipe), key files, OpenSSH certificates,
  keyboard-interactive and passwords.
- Each server prompt is shown in a dialog that honors the echo flag and makes links and device codes
  copyable. This covers multi-factor and device-code sign-in.
- Passwords are asked for every time unless the user saves them in the system's credential store.

## MobaXterm import

- Reads `MobaXterm.ini` and exported `.mxtsessions`. The format is undocumented; what is known is in
  `crates/termpeek-import/FORMAT.md`. Unknown session types are listed, not dropped.
- Saved passwords can be decrypted with the master password the user types. It is kept in memory
  only, results are verified before anything is saved, and a mismatch stops the import.

## Local terminals

- `portable-pty`: ConPTY on Windows, forkpty elsewhere, feeding the same terminal component.
- Windows lists PowerShell, cmd, WSL distributions and Git Bash. Others use `$SHELL` and
  `/etc/shells`.

## X11

- A session with X11 on requests it for each shell with a random fake cookie. X11 channels are
  refused unless such a shell is open, and the fake cookie is swapped for the real one only after it
  was checked. See the X11 section of the threat model.

## AI agents

- An agent talks MCP to `termpeek mcp`, which passes each call to the running app through a
  user-only socket. The agent works in ordinary tabs that the user sees, and reaches only terminals
  it opened. Connecting, host keys and passwords stay with the user.
