<div align="center">

<img src="src-tauri/icons/128x128.png" width="96" height="96" alt="">

# Termpeek

An SSH client with tabs, split panes and a file browser that follows your terminal.

[![CI](https://github.com/gotoel/termpeek/actions/workflows/ci.yml/badge.svg)](https://github.com/gotoel/termpeek/actions/workflows/ci.yml)
[![Security](https://github.com/gotoel/termpeek/actions/workflows/security.yml/badge.svg)](https://github.com/gotoel/termpeek/actions/workflows/security.yml)
[![License: MIT or Apache-2.0](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)](#license)

![Termpeek with the session list and three terminals on one server](docs/media/overview.png)

</div>

Termpeek is a desktop SSH client for people who keep many servers open at once, and for anyone who
misses MobaXterm on Linux or macOS. It contacts only the servers you connect to: no account, no
telemetry, no cloud.

## Features

| | |
|---|---|
| ![The file browser changes folder with the terminal](docs/media/files.gif) **Files follow the terminal.** `cd` and the file browser goes along. Upload, download, or edit a file in your own editor. | ![A command typed into three panes at once](docs/media/splits.gif) **Split panes.** Add panes without signing in again, and type in all of them at once. |
| ![Switching a tunnel off and on](docs/media/tunnels.gif) **Tunnels and jump hosts.** Local, remote and SOCKS forwarding, through as many jump hosts as you need. | ![Changing the layout in Settings](docs/media/layouts.gif) **Four layouts.** Classic, Editor, Native and Rail, with dark and light themes. |

- **Sessions** in folders with icons and colors. Open a whole folder at once. Tabs come back after a
  restart.
- **Sign-in** with ssh-agent, keys, hardware keys, OpenSSH certificates and multi-factor prompts.
  Passwords are kept only in your system's credential store.
- **Import** from MobaXterm, saved passwords included, and from `~/.ssh/config`.
- **Snippets**, highlighted words, X11 forwarding, and load, memory and disk of Linux servers.
- **Sharing**: send connections to someone else as an encrypted file.
- **AI agents** can work in tabs you watch and stop. Off by default; see [below](#ai-agents).

## Status

Termpeek is young. It is developed and tested on Linux. The code compiles for Windows, but Windows
and macOS have not been tested yet, and there has been no independent security audit. Read the
[threat model](docs/threat-model.md) before relying on it at work.

## Install

Installers for Linux (AppImage, deb), Windows and macOS are on the
[releases page](https://github.com/gotoel/termpeek/releases). They are not signed yet, so Windows and
macOS warn before the first start. To build it yourself:

```sh
git clone https://github.com/gotoel/termpeek && cd termpeek
npm --prefix frontend ci
cargo tauri build
```

The tools this needs are listed in the [development guide](docs/development.md). With Nix on Linux,
`scripts/install-desktop.sh` builds Termpeek and adds it to your app menu.

## Use

Type `user@host` in the box at the top left, or press **+** in the session list to save a server. To bring
over what you have, use **Sessions > Import sessions**.

From a terminal:

```sh
termpeek deploy@example.com
```

### AI agents

An agent that speaks [MCP](https://modelcontextprotocol.io) can open terminals on your saved servers. It
works in its own tabs: you see everything it types, and **Stop** takes the terminal back. You are asked
before it first uses a server, and it never gets a password or key.

Turn it on in **Settings > AI agents**, which also shows the command that connects your agent. For Claude
Code it looks like this:

```sh
claude mcp add termpeek -- /path/to/termpeek mcp
```

Not available on Windows yet.

## Security

- Host keys are checked at every hop. A changed key blocks the connection.
- Post-quantum key exchange is preferred, and weak algorithms are off unless a session turns them on.
- Server output, file names and imported files are treated as hostile. The parsers for imports, host keys and
  folder tracking are fuzzed.
- The interface never receives your passwords, keys or local file paths.

More in the [threat model](docs/threat-model.md) and the
[security requirements](docs/security-requirements.md). To report a vulnerability, see
[SECURITY.md](SECURITY.md).

## Documentation

- [Development](docs/development.md): tools, running, testing
- [Architecture](docs/architecture.md): how the code is organized
- [Design notes](docs/design.md): how features work and why
- [Interface contract](docs/ipc.md): commands and events between frontend and backend
- [Releasing](docs/releasing.md)
- [Changelog](CHANGELOG.md)

Contributions are welcome: start with [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either the [MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your
option. Bundled fonts have their own license, listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
