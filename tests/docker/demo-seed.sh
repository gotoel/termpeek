#!/usr/bin/env bash
# Writes a demo config directory: a sessions file with fictional names pointing at the
# tests/docker hosts, using the throwaway key from .secrets/.
#
#   tests/docker/setup.sh                       # hosts up, secrets generated
#   tests/docker/demo-seed.sh [DIR] [--no-known-hosts]
#   TERMPEEK_DEMO_DIR=DIR cargo run -p termpeek-app # debug build, or --features demo
#
# DIR defaults to tests/docker/.demo (gitignored) and must not already hold a
# sessions.json (delete it to reseed). With --no-known-hosts the demo starts
# without trusted host keys, so the first connect shows the host-key prompt.
# Demo mode never touches the OS credential store: sessions use key auth only.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SECRETS="$HERE/.secrets"
DIR="$HERE/.demo"
KNOWN=1
for a in "$@"; do
  case "$a" in
    --no-known-hosts) KNOWN=0 ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    -*) echo "unknown option: $a" >&2; exit 2 ;;
    *) DIR="$a" ;;
  esac
done

[[ -f "$SECRETS/env" && -f "$SECRETS/id_ed25519" ]] || {
  echo "run tests/docker/setup.sh first (no $SECRETS/env)" >&2; exit 1; }
# shellcheck disable=SC1091
. "$SECRETS/env"

case "$DIR" in /*) ;; *) DIR="$PWD/$DIR" ;; esac
if [[ -e "$DIR/sessions.json" ]]; then
  echo "$DIR/sessions.json exists; remove it to reseed" >&2; exit 1
fi

umask 077
mkdir -p "$DIR"
chmod 700 "$DIR"

KEY="$SECRETS/id_ed25519"
# The key path is written into JSON; refuse characters that would need escaping.
case "$KEY" in *[\"\\]*) echo "key path contains quote or backslash: $KEY" >&2; exit 1 ;; esac

# Fixed ids so scenes are reproducible.
BASTION=0b6f2a1e-6c1d-4c58-9a0e-2f1f5c0d0e01
DB=0b6f2a1e-6c1d-4c58-9a0e-2f1f5c0d0e02
APP=0b6f2a1e-6c1d-4c58-9a0e-2f1f5c0d0e03
FWD=0b6f2a1e-6c1d-4c58-9a0e-2f1f5c0d0e04

cat >"$DIR/sessions.json" <<JSON
{
  "version": 1,
  "sessions": [
    {
      "id": "$APP", "name": "app-prod-01", "folder": "Production/EU",
      "host": "127.0.0.1", "port": $TERMPEEK_TEST_TARGET_PORT, "user": "tester",
      "auth": { "kind": "key", "keyPath": "$KEY" },
      "jump": [],
      "forwards": [
        { "id": "$FWD", "kind": "local", "bindHost": "127.0.0.1", "bindPort": 15432,
          "targetHost": "127.0.0.1", "targetPort": 22, "autoStart": false }
      ],
      "env": "production", "followCwd": true, "x11": false, "agentForward": false,
      "legacyAlgos": false
    },
    {
      "id": "$DB", "name": "db-staging-02", "folder": "Staging",
      "host": "hidden", "port": 22, "user": "tester",
      "auth": { "kind": "key", "keyPath": "$KEY" },
      "jump": ["$BASTION"], "forwards": [],
      "env": "staging", "followCwd": true, "x11": false, "agentForward": false,
      "legacyAlgos": false
    },
    {
      "id": "$BASTION", "name": "bastion-eu", "folder": "Infrastructure",
      "host": "127.0.0.1", "port": $TERMPEEK_TEST_BASTION_PORT, "user": "tester",
      "auth": { "kind": "key", "keyPath": "$KEY" },
      "jump": [], "forwards": [],
      "env": "dev", "followCwd": true, "x11": false, "agentForward": false,
      "legacyAlgos": false
    }
  ]
}
JSON
chmod 600 "$DIR/sessions.json"

if [[ "$KNOWN" == 1 ]]; then
  # The app-owned known_hosts of demo mode lives in the demo dir.
  grep -E "^(\[127\.0\.0\.1\]:($TERMPEEK_TEST_TARGET_PORT|$TERMPEEK_TEST_BASTION_PORT) |hidden )" \
    "$SECRETS/known_hosts" >"$DIR/known_hosts"
  chmod 600 "$DIR/known_hosts"
fi

echo "Demo config written to $DIR"
echo "Run: TERMPEEK_DEMO_DIR=$DIR cargo run -p termpeek-app"
