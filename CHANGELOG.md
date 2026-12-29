# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [0.1.1] - 2026-12-29

### Added

- Rail layout: an icon strip, a session list in color, and files below the terminal. Folders without a
  picked color or icon get one automatically
- Graphite Dark and Graphite Light themes
- Your own pictures as folder and session icons

### Security

- Updated `zbus`, used on Linux, for RUSTSEC-2026-0724

## [0.1.0] - 2026-12-24

The first release.

### Added

- SSH terminals in tabs and split panes, with typing in all panes at once
- Saved sessions in folders with icons and colors; opening a whole folder; tabs restored at start
- File browser that follows the terminal's folder, with upload, download and editing in your own editor
- Jump hosts, and local, remote and SOCKS port forwarding
- Sign-in with ssh-agent, keys, OpenSSH certificates, multi-factor prompts and passwords kept in the
  system's credential store
- Import from MobaXterm and `~/.ssh/config`
- X11 forwarding
- Snippets, highlighted words, and load, memory and disk of Linux servers
- Session logs with secrets removed (off by default)
- Encrypted files for sharing connections
- `termpeek user@host` and `ssh://` links, which always ask before connecting
- AI agents over MCP, in tabs you can watch and stop (off by default)
- Three layouts, dark and light themes, editable keyboard shortcuts
