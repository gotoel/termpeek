# Development

## Tools

- Rust 1.88 or newer with `rustfmt` and `clippy`
- Node.js 22 or newer
- Tauri CLI: `cargo install tauri-cli --version "^2" --locked`
- System libraries:
  - Debian, Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev libdbus-1-dev libssl-dev pkg-config`
  - Fedora: `sudo dnf install webkit2gtk4.1-devel gtk3-devel libsoup3-devel librsvg2-devel dbus-devel openssl-devel`
  - macOS: Xcode command line tools
  - Windows: Visual Studio Build Tools (C++ workload); WebView2 comes with Windows 11
- Docker with compose v2, for the integration tests

With Nix everything is in `shell.nix`: enter it with `nix-shell`, or prefix a command with
`nix-shell --run "..."`.

## Run

```sh
npm --prefix frontend ci
cargo tauri dev
```

The interface also runs alone in a browser, against a built-in fake backend with made-up servers:

```sh
npm --prefix frontend run dev      # http://localhost:1420
```

Add `?demo=1` to open a few sessions at once. Other options are listed in `frontend/src/demo.ts`.

To keep a test copy away from your own sessions, set `TERMPEEK_DEMO_DIR` to an empty folder. Debug builds
then keep everything there and do not use the credential store.

## Checks

CI runs all of these:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
cargo audit --deny warnings
cd frontend && npx tsc -b && npm run lint && npm test && npm run build
```

### Integration tests

They run against real OpenSSH servers in Docker, and skip themselves when those are not up:

```sh
tests/docker/setup.sh              # makes throwaway keys, starts the servers
. tests/docker/.secrets/env
cargo test --workspace -- --test-threads=4
tests/docker/setup.sh down
```

Servers, users and variables are described in `tests/docker/README.md`.

### Fuzzing

See `fuzz/README.md`.

## Demo recordings

The GIFs in `docs/media/` are recorded from the interface with its fake backend by
[demoshot](https://github.com/gotoel/demoshot), so they never show a real server:

```sh
nix run .#media -- --check         # trial run
nix run .#media                    # record into docs/media/
```

The scenes are in `docs/demo/scenes.sh`.
