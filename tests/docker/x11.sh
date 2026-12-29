#!/usr/bin/env bash
# Runs a remote xeyes through Termpeek's X11 forwarding: a throwaway OpenSSH
# container with X11Forwarding on, and a private Xvfb display that requires a
# cookie. Never touches your own display. Usage: tests/docker/x11.sh [shot.png]
# Requires docker, Xvfb, xauth, xwininfo, xwd, magick (ImageMagick) and
# ssh-keygen. On NixOS:
#   nix-shell -p xvfb xauth xwininfo xwd imagemagick --run tests/docker/x11.sh
set -euo pipefail
SHOT="$(realpath -m "${1:-x11.png}")"
cd "$(dirname "${BASH_SOURCE[0]}")"
S="$PWD/.secrets"
# Only when missing: `keys` rewrites .secrets/env, which may name custom ports.
[[ -f "$S/.complete" ]] || ./setup.sh keys >/dev/null
W="$(mktemp -d)"
NAME="termpeek-x11-test-$$"
XPID=
cleanup() {
  docker rm -f "$NAME" >/dev/null 2>&1 || true
  [[ -z "$XPID" ]] || kill "$XPID" 2>/dev/null || true
  rm -rf "$W"
}
trap cleanup EXIT

docker build -q -t termpeek-test-sshd-base image >/dev/null
docker build -q -t termpeek-test-sshd-x11 - >/dev/null <<'DOCKER'
FROM termpeek-test-sshd-base
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends x11-apps xauth \
 && rm -rf /var/lib/apt/lists/* \
 && sed -i 's/^X11Forwarding no/X11Forwarding yes/' /etc/ssh/termpeek/sshd_modern.conf
DOCKER
docker run -d --name "$NAME" -e HOST_NAME=target -v "$S:/secrets:ro" -p 127.0.0.1::22 termpeek-test-sshd-x11 >/dev/null
PORT="$(docker port "$NAME" 22/tcp | head -n1 | sed 's/.*://')"

export XAUTHORITY="$W/Xauthority"
COOKIE="$(head -c 16 /dev/urandom | od -An -tx1 | tr -d ' \n')"
D=90
while [[ -e /tmp/.X11-unix/X$D || -e /tmp/.X$D-lock ]]; do D=$((D + 1)); done
export DISPLAY=":$D"
touch "$XAUTHORITY"
xauth -q add "$DISPLAY" . "$COOKIE"
Xvfb "$DISPLAY" -screen 0 640x480x24 -auth "$XAUTHORITY" -nolisten tcp >"$W/xvfb.log" 2>&1 &
XPID=$!
for _ in $(seq 1 50); do xwininfo -root >/dev/null 2>&1 && break; sleep 0.1; done
if XAUTHORITY=/dev/null xwininfo -root >/dev/null 2>&1; then
  echo "Xvfb accepts clients without a cookie; this would prove nothing" >&2
  exit 1
fi

export TERMPEEK_TEST_X11_PORT="$PORT" TERMPEEK_TEST_X11_REAL_COOKIE="$COOKIE" TERMPEEK_TEST_X11_SHOT="$W/shot.xwd"
export TERMPEEK_TEST_X11_KEY="$S/id_ed25519"
cd ../..
nix_or_plain() { if command -v nix-shell >/dev/null; then nix-shell --run "$*"; else bash -c "$*"; fi; }
nix_or_plain "cargo test -p termpeek-app --test x11 -- --nocapture"
magick "xwd:$W/shot.xwd" "$SHOT"
echo "screenshot: $SHOT"
