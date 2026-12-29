#!/usr/bin/env bash
docker rm -f termpeek-core-test-sshd >/dev/null 2>&1 || true
if [ -n "${TERMPEEK_TEST_SECRETS_DIR:-}" ] && [ -d "$TERMPEEK_TEST_SECRETS_DIR" ]; then rm -rf "$TERMPEEK_TEST_SECRETS_DIR"; fi
