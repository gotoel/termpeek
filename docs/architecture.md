# Architecture

Termpeek is a [Tauri 2](https://tauri.app) app: a Rust backend, with the operating system's web view
for the interface.

```
crates/termpeek-core     SSH: connections, sign-in, host keys, shells, SFTP, forwards, jump hosts, X11
crates/termpeek-store    sessions, settings and tabs on disk; the system credential store
crates/termpeek-import   MobaXterm and ssh_config import (no network)
src-tauri/               the app: commands, permissions, agent control, sharing, session logs
frontend/                interface: React, TypeScript, xterm.js, Vite
fuzz/                    cargo-fuzz targets for every parser of untrusted input
tests/docker/            OpenSSH servers for integration tests
```

The three crates do not depend on Tauri, so SSH behavior is testable without a window. `src-tauri`
validates input and delegates to them.

## Frontend and backend

- [ipc.md](ipc.md) is the contract: every command, event and shared type.
- Only `frontend/src/ipc/` may call the backend. It has two implementations: the real one, and a mock
  that lets the whole interface run in an ordinary browser.
- Terminal output travels as raw bytes on one channel per pane.
- The interface is treated as untrusted. It never receives a password, key or local path; it holds
  ids and single-use tokens.

State lives in one store (`frontend/src/state/store.ts`) that is changed through
`frontend/src/state/actions.ts`. Terminals are kept outside React, so moving a pane or switching
layouts does not recreate them. `frontend/tests/architecture.test.ts` enforces these boundaries.

## App shell security

- **Content security policy** (`src-tauri/tauri.conf.json`): only the app's own files, no remote
  origins. The one relaxation is `style-src 'unsafe-inline'`, because xterm.js creates `<style>`
  elements at runtime. `dangerousDisableAssetCspModification` is limited to `style-src` for the same
  reason: a nonce there would make browsers ignore `'unsafe-inline'`. A unit test fails if the policy
  gains a remote source, a wildcard or `unsafe-eval`.
- **Permissions** (`src-tauri/capabilities/default.json`): one entry per command, and nothing for
  shell, files, HTTP or dialogs. Native dialogs open from Rust. A unit test keeps the command list,
  the manifest and the permissions in step.
- **`freezePrototype` is off** because xterm.js assigns `toString` on a plain object while loading and
  fails once `Object.prototype` is frozen.

## Placeholder frontend

`frontendDist` points at `frontend/dist`, which exists only after `npm run build`, and Tauri refuses to
compile without it. If it is missing, `src-tauri/build.rs` uses `src-tauri/placeholder-dist/` and prints
a warning, so `cargo build` works on a fresh clone.
