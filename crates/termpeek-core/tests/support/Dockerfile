# Throwaway OpenSSH test host for termpeek-core integration tests.
# Everything here (passwords, keys, CA) is generated for tests only and is
# never used anywhere else. Two sshd instances run in one container:
#   2222  modern "target" host (password, keyboard-interactive, keys, certs)
#   2223  "legacy" host that only offers ssh-rsa / group14-sha1 / CBC / hmac-sha1
FROM debian:stable-slim
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server bash zsh \
 && rm -rf /var/lib/apt/lists/* \
 && mkdir -p /run/sshd /secrets
COPY setup.sh /setup.sh
RUN bash /setup.sh
EXPOSE 2222 2223
CMD ["/bin/sh", "-c", "/usr/sbin/sshd -f /etc/ssh/sshd_legacy && exec /usr/sbin/sshd -D -e -f /etc/ssh/sshd_target"]
