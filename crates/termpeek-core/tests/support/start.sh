#!/usr/bin/env bash
# Builds and starts the throwaway test host bound to 127.0.0.1 on random high
# ports, copies the generated test secrets to a temp dir and prints `export`
# lines for the env vars the integration tests read. Usage:
#   eval "$(crates/termpeek-core/tests/support/start.sh)"
#   cargo test -p termpeek-core
#   crates/termpeek-core/tests/support/stop.sh
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
NAME=termpeek-core-test-sshd
docker build -q -t termpeek-core-test-sshd "$HERE" >/dev/null
docker rm -f "$NAME" >/dev/null 2>&1 || true
docker run -d --name "$NAME" -p 127.0.0.1::2222 -p 127.0.0.1::2223 termpeek-core-test-sshd >/dev/null
SECRETS="$(mktemp -d)"
chmod 700 "$SECRETS"
docker cp -q "$NAME":/secrets/. "$SECRETS"
chmod 600 "$SECRETS"/*
port() { docker port "$NAME" "$1/tcp" | head -n1 | sed 's/.*://'; }
for _ in $(seq 1 50); do
  if docker logs "$NAME" 2>&1 | grep -q 'listening on'; then break; fi
  sleep 0.1
done
echo "export TERMPEEK_TEST_TARGET_PORT=$(port 2222)"
echo "export TERMPEEK_TEST_LEGACY_PORT=$(port 2223)"
echo "export TERMPEEK_TEST_SECRETS_DIR=$SECRETS"
echo "export TERMPEEK_TEST_USER=$(cat "$SECRETS/user")"
