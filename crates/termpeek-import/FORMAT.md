# MobaXterm and OpenSSH import: format notes

Research notes backing `termpeek-import`. The MobaXterm session format is undocumented; the
field map below was cross-checked against the sources listed, then encoded as the
table-driven parser in `src/mobaxterm.rs`. Where a field could not be confirmed it is marked
**UNVERIFIED** and the parser either ignores it or emits a per-session warning rather than
guessing. A real redacted sample from the user (see end) would upgrade several
single-source items to confirmed.

## Sources

- HyperSine, *how-does-MobaXterm-encrypt-password* (reference implementation + README with
  published test vectors): <https://github.com/HyperSine/how-does-MobaXterm-encrypt-password>
  (README and `python3/MobaXtermCipher.py`, `python3/ShowMobaXterm.py`). Mirror:
  <https://gitee.com/yijianh/how-does-MobaXterm-encrypt-password>.
- Ruzgfpegk, *sessionator* — an open-source MobaXterm/`.mxtsessions` importer/exporter in
  PHP. The authoritative field-by-field map:
  <https://github.com/Ruzgfpegk/sessionator> (`src/Formats/MobaXterm/SSH.php`,
  `SFTP.php`, `Input.php`, `SettingBlock.php`, and `public_html/MobaXterm-importTest.mxtsessions`).
- Ruzgfpegk, format write-up gist (same author, prose form, folder/escape conventions):
  <https://gist.github.com/Ruzgfpegk/ab597838e4abbe8de30d7224afd062ea>.
- Rapid7 Metasploit `post/windows/gather/credentials/moba_xterm` (independently implements
  HyperSine's scheme): <https://www.rapid7.com/db/modules/post/windows/gather/credentials/moba_xterm>.
- XMCyber, *Extracting Encrypted Credentials From Common Tools 2* (independent analysis of
  the DPAPI-wrapped master key in newer versions):
  <https://www.xmcyber.com/blog/extracting-encrypted-credentials-from-common-tools-2/>.
- CVE-2025-0714 (confirms the zero IV / per-password master-key design, versions < 25.0):
  <https://nvd.nist.gov/vuln/detail/CVE-2025-0714>.

Note: the primary field map (positions beyond host/port/user) comes from one author
(Ruzgfpegk's gist + sessionator code). Host/port/user order is additionally confirmed by
several converters/CSV-import docs. The format changes between MobaXterm versions; sessionator
was reverse-engineered against ~v23.6, so older files have fewer trailing fields (the parser
tolerates this).

## File shape

- Encoding: **Windows-1252**, CRLF line endings. Exports are sometimes UTF-8 with BOM (and
  occasionally UTF-16). The decoder (`src/text.rs`) honours a UTF-8/UTF-16 BOM and otherwise
  decodes Windows-1252 (a total mapping, so arbitrary bytes never fail). *Confirmed* (multiple
  sources).
- Sections `[Bookmarks]` and `[Bookmarks_N]`. Each holds `SubRep=` (folder path, backslash
  separated; `""` = root "User sessions") and `ImgNum=` (folder icon), then one `name=value`
  line per session. `N` orders folders top-to-bottom. Nested folders use backslash paths in
  `SubRep` (e.g. `Production\Databases`). *Confirmed.*

## Session line

```
<name>= <reconnect> # <icon> # <group1> # <terminal> # <tabmode> # <comment> # <tabcolor>
```

- Split on `#`. `group1` (index 2) holds the `%`-separated session fields; index 0 of
  `group1` is the **session type number**. Later `#` groups are terminal/tab settings we do
  not import. The leading element before the first `#` is a reconnect flag (a space, or
  `; logout`). *Confirmed* (sessionator `Input.php::decodeIndividualSession`).
- Session type numbers (group1 field 0): `0`=SSH, `4`=RDP, `5`=VNC, `7`=SFTP, `11`=Browser.
  *Confirmed* (sessionator `Input.php::SESSION_TYPES`). Other numbers (telnet, serial, WSL,
  shell, …) are **UNVERIFIED**: kept and reported as `not imported: type <n>`, never dropped.
  (The `#109#`, `#98#`, … value is the *icon*, not the type — do not key off it.)

### SSH (type 0) group1 field positions — used by the parser

| Idx | Meaning | Status |
|----:|---------|--------|
| 0 | session type (`0`) | confirmed |
| 1 | remote host | confirmed (multi-source) |
| 2 | port | confirmed (multi-source) |
| 3 | username | confirmed (multi-source) |
| 5 | X11 forwarding (`-1` on / `0` off) | confirmed (sessionator) |
| 7 | startup command | confirmed (sessionator) |
| 8 | gateway host(s), `__PIPE__`-separated | confirmed (sessionator) |
| 9 | gateway port(s) | confirmed (sessionator) |
| 10 | gateway user(s) | confirmed (sessionator) |
| 14 | private key path | confirmed (sessionator) |
| 15 | gateway private key(s) | confirmed (sessionator) |
| 34 | agent forwarding (`-1`/`0`) | confirmed (sessionator) |
| 35 | private-key certificate path | confirmed (sessionator) |

Fields 4, 11–13, 16–33, 36–38 (proxy settings, SSH version, kex/cipher lists, `preferKnownServerAlgs`,
and three genuinely unknown slots #4/#18/#38) exist and are documented by sessionator but are
not needed for the `ImportedSession` output, so the parser ignores them. Trailing fields absent
in older files are tolerated.

### SFTP (type 7) group1 field positions — used by the parser

| Idx | Meaning | Status |
|----:|---------|--------|
| 1 | remote host | confirmed (sessionator `SFTP.php`) |
| 2 | port | confirmed |
| 3 | username | confirmed |
| 9 | private key path | confirmed |

SFTP has no gateway or X11 fields in this layout, so those are left unset.

### Escaping and placeholders

- Startup command: `;` ⇄ `__PTVIRG__`, `"` ⇄ `__DBLQUO__`, `|` ⇄ `__PIPE__`. Gateways are
  `__PIPE__`-separated. Proxy command `%` ⇄ `__PERCENT__`; comment `#` ⇄ `__DIEZE__`.
  The parser decodes the full placeholder set so none leaks into output. *Confirmed*
  (sessionator + gist).
- Path placeholders: `_ProfileDir_`, `_MyDocuments_`, `_CurrentDrive_` (drive letter). These
  are expanded **only** through a caller-supplied resolver; the crate never touches the
  filesystem or environment, and never expands `~` or env vars (S12). Unresolved placeholders
  are left intact and reported as a per-session warning.

## OpenSSH `~/.ssh/config`

Standard, documented format (`man ssh_config`). The importer maps `Host` blocks to sessions:
`HostName`, `Port`, `User`, `IdentityFile` (first wins), `CertificateFile`, `ProxyJump`
(first hop → gateway; extra hops warned), `ForwardAgent`, `ForwardX11`. `LocalForward`,
`RemoteForward`, `DynamicForward` are recognised and surfaced as warnings (not modelled in
`ImportedSession`). Wildcard/negated patterns (`*`, `?`, `!`) are skipped with a warning.
`Include` is never followed. `Match` blocks are ended-and-ignored; **`Match exec` is never
evaluated** (no command execution). Both `Key value` and `Key=value` forms and quoted paths
are handled.

## Password / credential decryption (`mobaxterm_pw`, feature-gated)

Implemented strictly from HyperSine's reference and validated against its **published test
vectors** (see `src/mobaxterm_pw.rs` tests — all pass):

1. **Master password set** — `decrypt_with_master`. AES-256-CFB8. Key = `SHA512(master)[..32]`;
   IV = `AES-256-ECB(key, 0x00¹⁶)`; ciphertext is Base64. Confirmed by vectors
   (`0XROpGmLAYVx`→`HyperSine`, `1du11XKQBOxud/FWh4ouWA==`→`Lw3+cZ2s.w@U@f]U`, master `12345678`).
   Also independently corroborated by Rapid7 and XMCyber, and the zero-IV design by CVE-2025-0714.
2. **No master password** — `decrypt_password_no_master` (registry `P` / `[Passwords]`, keyed
   by system + connection identity) and `decrypt_credential_no_master` (registry `C` /
   `[Credentials]`, keyed by `SessionP`). Custom nibble-substitution scheme. Confirmed by
   vectors (`SessionP=165821882556840`; sys `ShadowSurface`/`DoubleSine`, conn `45.32.110.171`/`root`).

3. **MobaXterm 25 and later** — values starting `_@`. Same key (SHA-512 of the master
   password, UTF-8; Windows-1252 is also tried), AES-256-CFB8, but a per-value IV: the 16
   characters after `_@`, as ASCII bytes. Two more characters follow; the ciphertext is the
   Base64 from character 20, with `@`/`_` standing for `+`/`/`. Source: the public v25+
   decryptor (kipavy's GitHub gist "MobaXterm v25+/v26 password decryptor", May 2026).
   **No published test vectors**: our tests round-trip our own encryption, and a real file is
   confirmed only by verifying (below). Files can mix both formats.

`[Credentials]` lines are `name=user:encrypted`. A session whose user field is `[name]` uses
that credential: the parser fills in its user name and sets `ImportedSession::credential`.

**Status:** schemes 1 and 2 confirmed with vectors; scheme 3 unconfirmed by vectors. The
feature is on by default in the app since 2026-12-19.

### Verifying the master password

AES-CFB8 has no MAC, so a wrong master password decrypts to garbage rather than
failing. MobaXterm's own verifier, `SHA512(master)`, sits DPAPI-protected in the Windows
registry (`HKCU\Software\Mobatek\MobaXterm\M`, XM Cyber) and is not in the `.ini`.

`unlock` therefore verifies the whole file at once: every saved password in `[Passwords]`
and `[Credentials]` must decrypt to plausible text (UTF-8 or Windows-1252, no control
characters), and together they must be more than a wrong key could produce by luck.
Wrong-key CFB8 output is uniform, so the chance is the binomial tail of `len` random bytes
all being printable ASCII (95/256) or high bytes (128/256) with at least the observed number
of ASCII bytes (`ln_false_accept`). Accepted only below 1 in 10¹⁰ (`MAX_FALSE_ACCEPT`), about
24 ASCII characters in total. Otherwise: `Decrypt` (some entry implausible: wrong master
password) or `Unverifiable` (all plausible but too little text). Nothing is saved in either
case. With the registry check value (`master_matches`) a match verifies on its own.

Caveat: all-or-nothing. If some entries were encrypted with an older master password,
the right current one is reported as wrong.

`decrypt_with_master_checked` (one value, plausibility only) remains for callers with a
check value.

### Out of scope here (by design)

- **Registry and DPAPI access.** On newer versions the master-password hash is stored in
  `HKCU\Software\Mobatek\MobaXterm\M` wrapped with **Windows DPAPI**, and the no-master
  schemes need `SessionP`/system identity from the registry. Reading the registry and
  unwrapping DPAPI is the command layer's job (Windows-only); this crate takes the already-read
  values as parameters (`master: SecretString`, `session_p`, `sys_*`, `conn_*`). The exact
  DPAPI entropy/optional-entropy for the `M` value is **UNVERIFIED** here — XMCyber reports a
  20-byte prefix needed to be re-added before `CryptUnprotectData` succeeded, which conflicts
  with the usual ~60-byte DPAPI blob header; settle this against a real machine before wiring
  the Windows path.

## Secrets handling (S1/S3)

Master password in, secrets out, via `secrecy` types; intermediates (`SHA512` digest, derived
key, decoded bytes, plaintext) are `Zeroizing`. No `Debug`/`Display`/`Serialize` on plaintext.
Decryption failure returns a single constant message, `"could not decrypt with this master
password"`, regardless of cause.

## What a real redacted sample would settle

A redacted `MobaXterm.ini` from the user (hosts/users replaced, **passwords removed**), plus
the MobaXterm version it came from, would:

- Confirm the SSH field positions beyond host/port/user against a second, independent producer
  (currently single-author), especially gateway (8–10/15), key (14) and cert (35).
- Pin down the type numbers for telnet/serial/WSL/shell so those can be labelled precisely
  instead of `type <n>`.
- Reveal any version-specific field-count drift so the parser's tolerance is tuned correctly.
- For option (b): a sample of the registry `M`/`P`/`C` values (not the plaintext) and the
  version would let us finalise the DPAPI unwrap in the command layer.
