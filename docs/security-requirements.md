# Security requirements

Rules every change must keep. Code comments and tests refer to them by number (S1, S2, ...),
so numbers are never reused. A change that breaks one is not done. What Termpeek does and does
not protect against is in [threat-model.md](threat-model.md).

## Secrets

- S1. Passwords, key passphrases and decrypted private keys never cross IPC into the webview. The frontend refers to credentials by opaque id only. Password entry is the one inbound path: frontend sends it once to Rust, never receives it back.
- S2. Secrets at rest live only in the OS credential store (Windows Credential Manager, macOS Keychain, Linux Secret Service). If no store is available on Linux, refuse to save and say so; do not fall back to a file.
- S3. Secret-bearing Rust types use `secrecy`/`zeroize`, do not derive `Debug`/`Serialize`, and are never logged. No secrets in error strings.
- S4. Default auth preference: ssh-agent, then key file by path (not copied), then OpenSSH certificate, then keyboard-interactive, then saved password (opt-in per session).

## Connection

- S5. Host keys verified against `~/.ssh/known_hosts` plus an app-owned known-hosts file. Unknown host: blocking prompt showing fingerprint (SHA256) and key type. Changed key: hard block with no one-click bypass. Hashed known_hosts entries must be supported.
- S6. Jump hosts: every hop's host key is verified independently. Credentials for the target are never sent to the jump host (use `direct-tcpip` channel, i.e. ProxyJump semantics, not agent forwarding).
- S7. Agent forwarding and X11 forwarding off by default, per-session opt-in, with a visible indicator when on. Exception: MobaXterm's X11 setting is imported as is. X11 channels are accepted only while a shell that requested X11 is open, and the server never sees the real X11 cookie.
- S8. Port forwards bind to 127.0.0.1 by default. Binding to other interfaces requires an explicit per-tunnel choice with a warning. Remote forwards only connect to targets the user configured.
- S9. Disable legacy algorithms by default (ssh-rsa/SHA-1, CBC ciphers, DH group1). Allow per-session opt-in for old hosts, labelled as weak.

## Hostile server and hostile content

- S10. Treat all server output as untrusted. xterm.js: OSC 52 clipboard write off by default (prompt per session if enabled), no window-title or cursor-position report echoes that can inject input, bracketed paste on, warn on multi-line paste. Links open only http/https and only after click.
- S11. SFTP: server-supplied names are data. Reject names containing path separators, `..`, NUL, or Windows-reserved names when writing locally; resolve and confirm the final local path stays inside the chosen target folder. Never auto-execute or auto-open a downloaded file. Preserve no setuid bits; ignore server-sent absolute symlink targets on recursive download.
- S12. Imported files (MobaXterm ini, ssh config) are untrusted input: bounded sizes, no path expansion that executes anything, no shell-out with imported strings.

## App shell

- S13. Tauri: `csp` set to self only (no remote scripts, styles, fonts, or connect-src beyond the IPC scheme), no `dangerousRemoteDomainIpcAccess`, capabilities file lists exactly the commands used, no `shell` plugin with arbitrary execute, no `fs` plugin with broad scope. All file access goes through purpose-built Rust commands that validate paths.
- S14. Every IPC command validates its inputs in Rust (ids exist, paths are inside allowed roots, sizes bounded). The frontend is assumed compromisable.
- S15. No network calls other than the SSH connections the user starts. No telemetry, no update check, no remote fonts. The AI agent interface is a local socket, off by default.
- S16. Config and known-hosts files created with user-only permissions (0600 on Unix; default per-user ACL under %APPDATA% on Windows).
- S17. Session logging to disk off by default; when on, the file is user-only the UI shows it is recording, and lines that look like secrets are removed.

## Supply chain

- S18. `Cargo.lock` and the npm lockfile committed. CI runs `cargo audit`, `cargo deny check` (advisories, licences, sources) and `npm audit --omit=dev`. Keep the dependency count small; justify each new crate in the PR.
- S19. Every new command and every new source of untrusted input gets a security review before a release.
