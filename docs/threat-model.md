# Termpeek threat model

For a security team deciding whether Termpeek may be used. Plain summary first, details after.
Status as of 2026-12-20: **not independently audited.** Everything below describes the design
and two internal code reviews (one of the Rust backend, one of the web interface), not an
external assessment.

## In one paragraph

Termpeek is a desktop SSH client: terminals, SFTP file browser, port forwarding, jump hosts and
MobaXterm session import. It is built on Tauri 2 (a Rust backend with the operating system's own
web view as the interface), the russh SSH library and xterm.js. It talks only to the SSH servers
the user connects to: no telemetry, no update check, no remote fonts or scripts. Saved passwords
live only in the operating system's credential store. It protects against hostile servers,
hostile files and network attackers. It does **not** protect against malware already running as
the user, which no desktop SSH client can.

## What it protects

| Asset | Where it lives | Protection |
|---|---|---|
| Saved passwords and key passphrases | OS credential store only (Windows Credential Manager, macOS Keychain, Linux Secret Service) | Never written to Termpeek's own files; never sent to the interface; zeroized in memory after use. If no store is available it refuses to save (no file fallback). |
| Private keys | User's own key files, referenced by path | Read only when connecting; not copied. Agent and hardware keys (FIDO2 `sk-` keys via the agent) are supported and preferred. |
| SSH traffic | Network | SSH with modern algorithms only by default; post-quantum hybrid key exchange (ML-KEM-768 or sntrup761 with X25519) preferred and shown per connection. |
| Host identity | `~/.ssh/known_hosts` plus an app-owned file | Unknown key: blocking prompt with SHA-256 fingerprint. Changed key: hard block, no bypass. |
| Session list | `sessions.json` in the user's config folder | User-only permissions (0600/0700 on Unix), atomic writes, no secrets inside. |
| Local files | User's disk | The interface never handles local paths; Rust issues single-use tokens from native file dialogs. Downloads cannot escape the chosen folder, follow server symlinks or keep execute bits. |

## Who it defends against

1. **A hostile or compromised SSH server.** It controls everything it sends: terminal output,
   escape sequences, file names, banners, prompts. Defences: terminal output is rendered as text
   only (no HTML), clipboard-write (OSC 52) and report sequences are disabled, links open only
   http/https on Ctrl+click with the real target shown, file names are checked before anything is
   written locally, server-initiated channels (agent, unsolicited forwards, and X11 unless the
   session has it on) are refused,
   window titles and names are stripped of control and direction-override characters.
2. **A network attacker (man in the middle).** Defences: strict host-key checking per hop
   (including every jump host), no weak algorithms unless a session opts in and is labelled weak,
   strict key exchange against the Terrapin attack, post-quantum key exchange against
   record-now-decrypt-later.
3. **A hostile imported file** (a shared MobaXterm `.ini`/`.mxtsessions` or `ssh_config`).
   Defences: bounded parsers with fuzz tests, no path expansion or command execution, no imported
   port forwards or proxy commands; agent forwarding and startup commands from the file are
   imported switched off with a warning; MobaXterm's X11 setting is carried over as is (it is on by default there, so most imported sessions have it on; see
   "X11 forwarding" below), X11 from an `ssh_config` is still switched off; key paths pointing at network shares are refused
   (they would leak the Windows login hash).
4. **Malicious clipboard content** ("pastejacking"). Defences: control characters are stripped
   from pastes; any paste that could run a command (line breaks, or a trailing newline outside
   bracketed-paste mode, or "type in all panes" on) needs confirmation that shows the text.
5. **A bug in the interface code.** The interface is treated as untrusted: every one of the
   backend commands validates its inputs, checks which window owns the object, and never returns
   secrets. A strict content security policy blocks any script not shipped with the app.

## What it does not defend against

- **Malware running as the user.** It can read unlocked credential stores (on Windows and Linux
  any process of the user can), log keystrokes, read process memory, or drive an open session.
  The mitigation is at the account level: hardware-backed SSH keys (a YubiKey or other FIDO2
  key; the private key cannot be copied and each use needs a touch), short-lived SSH
  certificates, and endpoint security.
- **A compromised SSH server you log in to**, beyond what it sends to Termpeek: it sees your
  commands and anything you type, as with any client. Agent forwarding is off by default for this
  reason.
- **A compromised server while X11 forwarding is on** for that session: see the next section.
- **Interface script injection, if one were found.** The interface can open local terminals by
  design (it is a terminal app), so a script injection would amount to running commands as the
  user. Both reviews found no injection path (no HTML rendering of untrusted text anywhere), and
  the content security policy is the second line of defence. This is the main reason an external
  review is recommended before wide use.
- **Physical access to an unlocked machine.**

## X11 forwarding

Off for new sessions, on for sessions imported from MobaXterm that had it on. While it is on and
the connection is open, **anyone who controls the server (root, or your account there) can use
your local X server**: read the keystrokes and screen content of your other X11 apps, and send
them input. This is how X11 works, not a flaw that a client can remove: X11 does not separate
apps from each other. It equals OpenSSH's `ssh -Y` and MobaXterm's behaviour; the restricted
`ssh -X` mode (X11 SECURITY extension) is not implemented.

How much is exposed depends on the local X server:

- Windows (VcXsrv, Xming) and macOS (XQuartz): only X11 apps shown there, normally other
  forwarded apps. Not Windows or macOS apps, and not Termpeek.
- Linux with an X11 desktop: every app, Termpeek included. With Wayland: only apps that run
  through Xwayland, which includes Termpeek if it was started that way.

What Termpeek does about it:

- X11 is requested only for shells of a session with the setting on, never for jump hosts. X11
  channels are refused unless such a shell is open, and nothing is requested when no local X
  server is running.
- The server gets a random fake cookie, never the real one. An app must present the fake cookie
  before the local X server is contacted at all; the real one is swapped in locally. The fake
  cookie stops working when the last shell ends (apps already running stay connected).
- The status bar and Connection info show "X11 forwarding on" while it is really active.

If the local X server has access control switched off (VcXsrv's "Disable access control"),
anything that can reach its port can use it, with or without Termpeek. Advice: turn X11 off for
servers where you do not use graphical apps, above all for shared or less trusted ones.

## AI agents, links, sharing and logs (2026-12-22)

- **AI agents (off by default).** When on, Termpeek listens on a Unix socket in its user-only
  config folder (mode 0600, no network port). An agent can list saved servers, open terminals on
  them and type there. It reaches only terminals it opened, each is a marked tab, and Stop takes
  it back at once and sends Ctrl+C to what the agent left running. Host-key and password questions go to the user, never to the agent. The user is
  asked before an agent first uses a server; that question can be switched off except for servers
  marked production. **Any program running as the user can connect to the socket** and names itself, so the
  agent name in the question is a claim, not proof. An allowed agent can run anything the account
  on that server can. Text a server prints can also try to mislead the agent (prompt injection).
  Agents that run plain `ssh` are outside all of this. Not available on Windows yet.
- **ssh:// links and `termpeek user@host`.** Any web page can hold such a link, so it only leads
  to a question naming the address. It carries user, host and port; a link with a password is refused.
- **Sharing.** The file is encrypted with age under a random 20-character code (100 bits), shown
  once. It holds names, folders, labels, addresses, user names if wanted, jump hosts and tunnel
  definitions. The import names every host a connection goes through, and switches on nothing that
  weakens security. Someone with both file and code can read the addresses.
- **Session logs (off by default).** Only output of SSH terminals is logged, never keystrokes, so
  a password typed at a hidden prompt is not seen. Lines that look like secrets are removed first.
  The filter guesses: a short password that a server prints without a label such as `password=`
  can slip through. Files are user-only, capped in size and deleted after 14 days unless changed;
  that is checked at start and whenever a new log begins.
- **Snippets** are plain text in the settings file; the editor warns when one looks like a secret.

## Known gaps and decisions (2026-12-19)

- X11 forwarding was tested with OpenSSH and an X server on Linux only (2026-12-20); XQuartz,
  VcXsrv and Xming are untested.
- Not yet built or tested on Windows and macOS (CI is written but has not run). Windows-only
  defences (Mark-of-the-Web on downloads, network-share path refusal on real Windows paths,
  Windows agent pipe) are unverified.
- No signed releases and no update channel yet; see `docs/releasing.md`.
- `freezePrototype` (a Tauri hardening option) is off because xterm.js cannot load with it; the
  content security policy is what keeps foreign code out.
- MobaXterm saved-password import on Linux verifies the master password statistically across
  all saved entries (false-accept chance below 1 in 10 billion); with too few entries it refuses.
  The Windows registry check value is not read yet.
- The sntrup761 implementation comes from a pre-release crate (`sntrup-kem 0.1.0-rc.0`, pulled
  in by russh). ML-KEM, the preferred method, is not affected.
- Unmaintained-crate advisories through Tauri/GTK (ttf-parser, zbus_names, zvariant,
  zvariant_derive) and, at build time only, age (basic-toml) are accepted with no fix available; no known vulnerabilities (`cargo audit`).

## Assurance so far

- Rust: 290+ unit and integration tests, including Docker-hosted OpenSSH servers (key, agent,
  certificate, password, keyboard-interactive, changed host key, jump hosts, port forwards,
  malicious file names). Property-based fuzz tests for every parser of untrusted input.
- Frontend: unit tests including an automated contrast check of every theme.
- CI (written, not yet run): `cargo deny`, `cargo audit`, `npm audit`, clippy with warnings as
  errors, tests on Linux, Windows and macOS, weekly advisory scan.
- Two internal reviews (2026-12-19), and one of agent control, links, sharing and logs (2026-12-22).

## Recommended before wider use

1. An external review of the Rust command layer and the terminal/paste/link handling.
2. Running CI on all three platforms and fixing what it finds.
3. Signed builds (Windows Authenticode, Apple notarisation) and a signed update channel.
4. Prefer key or hardware-key authentication over saved passwords in deployment guidance.
