# Fuzzing and robustness tests

Goal: every parser that reads untrusted input (imported files, terminal output from the
remote, `known_hosts`, files on disk) must never panic, hang or use unbounded memory.

Two layers:

1. **Property tests** (`proptest`, run by plain `cargo test`) in
   `crates/*/tests/fuzz_props.rs`. Fast, deterministic regression layer. They use arbitrary
   bytes plus structured generators (valid section headers, `key=value` lines, `_@`-style
   values, UTF-8/UTF-16 BOMs, very long lines, thousands of sections) so inputs get past
   the first checks.
2. **cargo-fuzz / libFuzzer targets** in `fuzz/fuzz_targets/`. Coverage-guided, run for as
   long as you like. This directory is excluded from the main workspace
   (`exclude = ["fuzz"]` in the root `Cargo.toml`, own `[workspace]` and `Cargo.lock`).

## What is covered

| Entry point | Property test | Fuzz target |
|---|---|---|
| `termpeek_import::mobaxterm::parse_bytes` (.ini / .mxtsessions) | `termpeek-import` | `mobaxterm_parse` |
| `termpeek_import::ssh_config::parse_bytes` | `termpeek-import` | `ssh_config_parse` |
| `mobaxterm_pw::{unlock, decrypt_with_master, decrypt_password_no_master, decrypt_credential_no_master}` (feature `mobaxterm_pw`) | `termpeek-import` | `mobaxterm_pw` |
| `termpeek_core::cwd::Osc7Parser::feed`, `parse_osc7_payload`, `percent_decode` | `termpeek-core` | `osc7_feed` |
| `termpeek_core::KnownHosts::{check, known_algorithms}` (known_hosts file parsing, wildcard and hashed matching) | `termpeek-core` | `known_hosts` |
| `termpeek_core::pathsafe::{check_file_name, safe_local_path_for}` (remote file names) | `termpeek-core` | `pathsafe` |
| `termpeek_store::{SessionStore::open, SettingsStore::open, normalize_folder, valid_*}` (JSON files on disk) | `termpeek-store` | `store_files` |

Invariants checked beyond "no panic": parse output stays within `Limits`; every session has
a non-empty `source_id`; the folder tree lists exactly the returned sessions; each call
finishes within a wall-clock ceiling; OSC 7 results do not depend on how the stream is
chunked and the parser recovers after garbage; accepted OSC 7 paths are absolute and free of
control characters; accepted file names are single harmless path components; normalized
folders are idempotent and bounded.

Not covered (need a live SSH peer, so they are better tested with the Docker integration
tests): russh packet parsing, SFTP protocol decoding.

## Run the property tests

```sh
nix-shell --run "cargo test -p termpeek-import --features mobaxterm_pw --test fuzz_props"
nix-shell --run "cargo test -p termpeek-core --test fuzz_props"
nix-shell --run "cargo test -p termpeek-store --test fuzz_props"

# Soak: many more cases (release is much faster)
PROPTEST_CASES=100000 nix-shell --run "cargo test --release -p termpeek-import --features mobaxterm_pw --test fuzz_props"
```

Default is 256 cases per property (64 to 96 for the file-based and crypto ones), which keeps
each file well under 30 s. A failing case is shrunk and saved to
`crates/<crate>/tests/fuzz_props.proptest-regressions` (commit it; it is replayed first on
every run).

## Run the fuzz targets

Needs nightly Rust and cargo-fuzz. With Nix:

```sh
CF=$(nix build nixpkgs#cargo-fuzz --no-link --print-out-paths)   # or: cargo install cargo-fuzz
cd fuzz
nix-shell ../shell.nix --run "RUSTC_BOOTSTRAP=1 $CF/bin/cargo-fuzz list"
```

`RUSTC_BOOTSTRAP=1` lets the stable rustc from `shell.nix` accept the `-Z` flags cargo-fuzz
passes, so no nightly toolchain is needed. That rustc has no AddressSanitizer runtime, so
use `-s none` (still catches panics, aborts, stack overflows, OOM via `-rss_limit_mb` and
hangs via `-timeout`). With a real nightly you can drop `RUSTC_BOOTSTRAP` and `-s none` to get ASan.

```sh
cd fuzz
export RUSTC_BOOTSTRAP=1
$CF/bin/cargo-fuzz run -s none mobaxterm_parse -- \
    -max_total_time=60 -timeout=10 -rss_limit_mb=2048 -max_len=65536 seeds/mobaxterm
```

Targets: `mobaxterm_parse`, `ssh_config_parse`, `mobaxterm_pw`, `osc7_feed`, `known_hosts`,
`pathsafe`, `store_files`. `seeds/` holds a few valid inputs to start from (pass the directory
as an extra corpus argument). Corpus and crashes land in `fuzz/corpus/` and
`fuzz/artifacts/` (git-ignored).

## Turn a crash into a regression test

1. libFuzzer writes `fuzz/artifacts/<target>/crash-<hash>`. Minimise it:
   `cargo-fuzz tmin -s none <target> fuzz/artifacts/<target>/crash-<hash>`.
2. Inspect: `cargo-fuzz fmt -s none <target> <file>`.
3. Add a plain test next to the matching property tests. For small inputs embed the bytes;
   for larger ones put the file in `crates/<crate>/tests/fixtures/` and use `include_bytes!`:

   ```rust
   #[test]
   fn regression_mobaxterm_<short_description>() {
       let input: &[u8] = b"[Bookmarks]\r\n...";   // minimised crash input
       let _ = termpeek_import::mobaxterm::parse_bytes(input, &Limits::default(), None);
   }
   ```

   Write it first so it fails (panics or times out), fix the library, and the test then
   passes forever. If the fix is not ready, mark it `#[ignore = "known panic: <where>"]` and
   link the issue.
4. Optionally extend the structured generators in `fuzz_props.rs` so the property tests
   find the whole class of inputs, not just this one.
