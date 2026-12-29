#!/usr/bin/env bash
# Termpeek integration-test hosts.
#
#   ./setup.sh            generate secrets if missing, build and start the hosts,
#                         wait until they answer, print ports and env vars
#   ./setup.sh keys       only generate secrets (into .secrets/, gitignored)
#   ./setup.sh env        print the env lines without the password
#                         (the full set is in .secrets/env: source it)
#   ./setup.sh down       stop and remove the containers and networks
#   ./setup.sh regen      delete .secrets/ and generate fresh ones
#
# Requires: docker with compose v2, ssh-keygen (on NixOS: nix-shell -p openssh).
# Everything generated here is throwaway test material; nothing is committed.
set -euo pipefail
umask 077

cd "$(dirname "${BASH_SOURCE[0]}")"
HERE="$(pwd)"
SECRETS="$HERE/.secrets"

: "${TERMPEEK_TEST_TARGET_PORT:=42201}"
: "${TERMPEEK_TEST_BASTION_PORT:=42202}"
: "${TERMPEEK_TEST_LEGACY_PORT:=42203}"
export TERMPEEK_TEST_TARGET_PORT TERMPEEK_TEST_BASTION_PORT TERMPEEK_TEST_LEGACY_PORT

gen_keys() {
  if [[ -f "$SECRETS/.complete" ]]; then
    return
  fi
  command -v ssh-keygen >/dev/null || { echo "ssh-keygen not found (nix-shell -p openssh)" >&2; exit 1; }
  rm -rf "$SECRETS"

  mkdir -p "$SECRETS"
  local s="$SECRETS"

  # Login password (also used for keyboard-interactive via PAM).
  head -c 48 /dev/urandom | base64 -w0 | tr -d '/+=' | cut -c1-24 | tr -d '\n' >"$s/password"

  # User keys: one in authorized_keys (ed25519), one RSA key (legacy host tests),
  # and a separate key that is NOT in authorized_keys and only works via its cert.
  ssh-keygen -q -t ed25519 -N '' -C tester@termpeek-test -f "$s/id_ed25519"
  ssh-keygen -q -t rsa -b 3072 -N '' -C tester-rsa@termpeek-test -f "$s/id_rsa"
  ssh-keygen -q -t ed25519 -N '' -C tester-cert@termpeek-test -f "$s/cert_ed25519"

  # User CA and a signed user certificate for principal "tester".
  ssh-keygen -q -t ed25519 -N '' -C termpeek-test-user-ca -f "$s/user_ca"
  ssh-keygen -q -s "$s/user_ca" -I tester-cert -n tester -V -5m:+52w "$s/cert_ed25519.pub"

  # A key with a passphrase, for passphrase-prompt tests. Passphrase = password.
  ssh-keygen -q -t ed25519 -N "$(cat "$s/password")" -C tester-pp@termpeek-test -f "$s/id_ed25519_passphrase"

  # Host keys, fixed per host so known_hosts below stays valid across restarts.
  for h in target bastion hidden; do
    mkdir -p "$s/hostkeys/$h"
    ssh-keygen -q -t ed25519 -N '' -C "$h" -f "$s/hostkeys/$h/ssh_host_ed25519_key"
  done
  mkdir -p "$s/hostkeys/legacy"
  ssh-keygen -q -t rsa -b 2048 -N '' -C legacy -f "$s/hostkeys/legacy/ssh_host_rsa_key"

  # Containers read the mounted secrets as root; host dirs must be traversable.
  chmod 0755 "$s" "$s/hostkeys" "$s"/hostkeys/*
  chmod 0644 "$s"/*.pub "$s"/hostkeys/*/*.pub
  touch "$s/.complete"
  echo "generated throwaway test secrets in $s"
}

write_known_hosts() {
  local s="$SECRETS" kh="$SECRETS/known_hosts"
  : >"$kh"
  local h p
  for pair in "target:$TERMPEEK_TEST_TARGET_PORT" "bastion:$TERMPEEK_TEST_BASTION_PORT" "legacy:$TERMPEEK_TEST_LEGACY_PORT"; do
    h="${pair%%:*}" p="${pair##*:}"
    printf '[127.0.0.1]:%s %s\n' "$p" "$(cut -d' ' -f1,2 "$s"/hostkeys/"$h"/ssh_host_*_key.pub)" >>"$kh"
  done
  # Seen from inside the docker network (ProxyJump bastion -> hidden:22).
  printf 'hidden %s\n' "$(cut -d' ' -f1,2 "$s/hostkeys/hidden/ssh_host_ed25519_key.pub")" >>"$kh"
  printf 'target %s\n' "$(cut -d' ' -f1,2 "$s/hostkeys/target/ssh_host_ed25519_key.pub")" >>"$kh"
}

write_ssh_config() {
  # For manual poking with the system client: ssh -F .secrets/ssh_config termpeek-hidden
  local s="$SECRETS"
  cat >"$s/ssh_config" <<CFG
Host *
  User tester
  IdentityFile $s/id_ed25519
  IdentitiesOnly yes
  IdentityAgent none
  UserKnownHostsFile $s/known_hosts
  StrictHostKeyChecking yes
  BatchMode yes

Host termpeek-target
  HostName 127.0.0.1
  Port $TERMPEEK_TEST_TARGET_PORT

Host termpeek-target-cert
  HostName 127.0.0.1
  Port $TERMPEEK_TEST_TARGET_PORT
  IdentityFile $s/cert_ed25519
  CertificateFile $s/cert_ed25519-cert.pub

Host termpeek-bastion
  HostName 127.0.0.1
  Port $TERMPEEK_TEST_BASTION_PORT

Host termpeek-hidden
  HostName hidden
  ProxyJump termpeek-bastion

Host termpeek-legacy
  HostName 127.0.0.1
  Port $TERMPEEK_TEST_LEGACY_PORT
  HostKeyAlgorithms ssh-rsa
  KexAlgorithms diffie-hellman-group14-sha1
  Ciphers aes128-cbc
  MACs hmac-sha1
CFG
}

print_env() {
  cat <<ENV
export TERMPEEK_TEST_TARGET_PORT=$TERMPEEK_TEST_TARGET_PORT
export TERMPEEK_TEST_BASTION_PORT=$TERMPEEK_TEST_BASTION_PORT
export TERMPEEK_TEST_LEGACY_PORT=$TERMPEEK_TEST_LEGACY_PORT
export TERMPEEK_TEST_SECRETS_DIR=$SECRETS
export TERMPEEK_TEST_USER=tester
ENV
  # The password is only written to the env file, not echoed to the console.
  if [[ "${1:-}" == "--with-password" ]]; then
    printf 'export TERMPEEK_TEST_PASSWORD=%s\n' "$(cat "$SECRETS/password")"
  fi
}

wait_ports() {
  local p deadline=$((SECONDS + 60))
  for p in "$TERMPEEK_TEST_TARGET_PORT" "$TERMPEEK_TEST_BASTION_PORT" "$TERMPEEK_TEST_LEGACY_PORT"; do
    until (exec 3<>"/dev/tcp/127.0.0.1/$p" && head -c 4 <&3 | grep -q SSH-) 2>/dev/null; do
      if ((SECONDS > deadline)); then
        echo "port $p did not answer; see: docker compose -f $HERE/compose.yaml logs" >&2
        exit 1
      fi
      sleep 0.5
    done
  done
}

case "${1:-up}" in
  keys) gen_keys; write_known_hosts; write_ssh_config; print_env --with-password >"$SECRETS/env" ;;
  regen) rm -rf "$SECRETS"; gen_keys; write_known_hosts; write_ssh_config; print_env --with-password >"$SECRETS/env" ;;
  env) print_env ;;
  down) docker compose -f compose.yaml down --remove-orphans ;;
  up)
    gen_keys
    write_known_hosts
    write_ssh_config
    print_env --with-password >"$SECRETS/env"
    docker compose -f compose.yaml up -d --build
    wait_ports
    echo
    echo "Termpeek test hosts are up (127.0.0.1 only):"
    echo "  target   127.0.0.1:$TERMPEEK_TEST_TARGET_PORT"
    echo "  bastion  127.0.0.1:$TERMPEEK_TEST_BASTION_PORT  (reaches hidden:22)"
    echo "  legacy   127.0.0.1:$TERMPEEK_TEST_LEGACY_PORT"
    echo "  user     tester   password file $SECRETS/password"
    echo
    echo "Env for the Rust tests (also written to $SECRETS/env):"
    print_env
    ;;
  *) echo "usage: $0 [up|keys|env|down|regen]" >&2; exit 2 ;;
esac
