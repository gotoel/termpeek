# Releasing Termpeek

A version tag builds installers for Linux, Windows and macOS and attaches them to a draft release. A
person checks and publishes it. Without the secrets below, builds are **unsigned**: Windows and macOS
warn before opening them.

## How to cut a release

1. Make sure `main` is green (workflows `CI` and `Security`).
2. Bump the version in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and
   `frontend/package.json` (keep them equal), then `cargo update -w` so
   `Cargo.lock` follows. In `CHANGELOG.md`, rename `Unreleased` to the version and date. Commit.
3. Tag and push: `git tag v0.1.0 && git push origin v0.1.0`. Only tags that
   match `v*` start `.github/workflows/release.yml`.
4. The workflow builds Linux (AppImage, deb), Windows (msi, nsis) and macOS
   (universal dmg) and attaches them to a **draft** GitHub release named after
   the tag.
5. Open the draft on GitHub, download and smoke-test each installer, edit the
   notes, then publish it by hand. The workflow never publishes.

The build jobs need `contents: write` only inside the release job; the
workflow-level permission is read-only.

## Secrets

Add them under Repository settings, Secrets and variables, Actions. Every one
is optional: when a secret is absent the workflow does not export the variable
and that signing step is skipped (checked by the "Optional signing
configuration" step).

| Secret | What it is |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Private key that signs updater artifacts (`.sig` files). Not an OS code-signing key. Only used once the updater exists (see below). |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password chosen when generating that key (may be empty if the key has none). |
| `APPLE_CERTIFICATE` | Base64 of the exported "Developer ID Application" certificate (`.p12`). |
| `APPLE_CERTIFICATE_PASSWORD` | Password set when exporting the `.p12`. |
| `APPLE_SIGNING_IDENTITY` | Certificate name, e.g. `Developer ID Application: Your Name (TEAMID)`. |
| `APPLE_ID` | Apple ID e-mail used for notarization. |
| `APPLE_PASSWORD` | An app-specific password for that Apple ID (not the account password). |
| `APPLE_TEAM_ID` | The 10-character team ID from the Apple Developer account. |

### How the owner obtains them

**Updater key (`TAURI_SIGNING_*`).** Run on your own machine, never in CI:

    npx tauri signer generate -w ~/.tauri/termpeek.key

(or `cargo tauri signer generate -w ~/.tauri/termpeek.key`). It prints a public
key and writes the private key. Store the private key and password in a
password manager; paste the private key (file contents) into
`TAURI_SIGNING_PRIVATE_KEY`. If the key is lost, installed apps can never
update to a new key. The public key later goes into `tauri.conf.json` when the
updater is added. Free.

**Apple (macOS signing and notarization).** Requires Apple Developer Program
membership (paid yearly; check current price). Then:
1. In Xcode or the developer portal, create a "Developer ID Application"
   certificate; export it from Keychain Access as `.p12` with a password.
2. `base64 -i cert.p12 | pbcopy` gives the value for `APPLE_CERTIFICATE`.
3. `APPLE_SIGNING_IDENTITY` is shown by `security find-identity -v -p codesigning`.
4. Create an app-specific password at appleid.apple.com for `APPLE_PASSWORD`.
5. `APPLE_TEAM_ID` is on the Membership page.
Without these, macOS builds are unsigned and not notarized.

**Windows signing.** Two options; neither is wired yet because no credential
exists. Unsigned installers work but show SmartScreen warnings.

- *Certificate thumbprint.* Buy a code-signing certificate from a CA (check
  current price; EV certificates cost more but get SmartScreen reputation
  sooner; since 2023 private keys must live on a hardware token or cloud HSM,
  so a plain downloadable `.pfx` is mostly gone). With a `.pfx` you would add
  secrets for the base64 certificate and password, import it on the runner
  (`certutil`/`Import-PfxCertificate`), and set
  `bundle.windows.certificateThumbprint` (plus `digestAlgorithm: "sha256"` and a
  `timestampUrl`) in `src-tauri/tauri.conf.json`.
- *Azure Trusted Signing (Artifact Signing).* Microsoft's managed service
  (monthly subscription; check current price and which regions and
  organisation types are eligible). Create an Azure account and a Trusted
  Signing account and certificate profile, complete identity validation,
  create a service principal, and store `AZURE_CLIENT_ID`,
  `AZURE_CLIENT_SECRET`, `AZURE_TENANT_ID` as secrets. Then set
  `bundle.windows.signCommand` in `tauri.conf.json` to call a signing CLI such as
  `trusted-signing-cli` (installed in the workflow with `cargo install`), as
  described in the Tauri "Windows code signing" guide.

Both options need a small workflow addition (install step, extra secrets) and a
`tauri.conf.json` change when you pick one. Do that in a normal PR so CI
validates it.

## Not set up yet

- **In-app updater.** The Tauri updater plugin is not in the app, no update
  endpoint exists and `createUpdaterArtifacts` is off. The updater secrets are
  accepted by the workflow but do nothing until the plugin, a public key in
  `tauri.conf.json` and a `latest.json` hosting plan are added.
- **Signing on all platforms** (all secrets above), and Linux package signing.
- **Windows and macOS** installers have never been built or tested. The code compiles for Windows.
- Flatpak/Snap/winget/Homebrew packaging.

## Security checks

`Security` runs on every push and pull request and weekly on a schedule:
`cargo deny check` (policy and advisory ignores in `deny.toml`),
`cargo audit --deny warnings` (ignores in `.cargo/audit.toml`) and
`npm audit --audit-level=high`. A few "unmaintained" advisories are ignored by
ID, each with its reason in `deny.toml`. Keep
the two ignore lists in sync and revisit when Tauri updates. Locally:
`nix-shell --run "cargo deny check && cargo audit"`.
