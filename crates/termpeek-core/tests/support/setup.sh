#!/bin/bash
# Runs at image build time. Generates a test user, client keys, a user CA and
# a signed certificate, and two sshd configs. Secrets are copied out of the
# container by start.sh into a temp dir (TERMPEEK_TEST_SECRETS_DIR).
set -euo pipefail
USER_NAME=termpeek
PASSWORD="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
PASSPHRASE="$(head -c 18 /dev/urandom | base64 | tr -d '/+=')"
useradd -m -s /bin/bash "$USER_NAME"
echo "$USER_NAME:$PASSWORD" | chpasswd
S=/secrets
printf '%s' "$PASSWORD" > $S/password
printf '%s' "$PASSPHRASE" > $S/passphrase
printf '%s' "$USER_NAME" > $S/user
ssh-keygen -q -t ed25519 -N '' -C termpeek-ed25519 -f $S/id_ed25519
ssh-keygen -q -t ecdsa -b 256 -N '' -C termpeek-ecdsa -f $S/id_ecdsa
ssh-keygen -q -t rsa -b 3072 -N '' -C termpeek-rsa -f $S/id_rsa
ssh-keygen -q -t ed25519 -N "$PASSPHRASE" -C termpeek-enc -f $S/id_ed25519_enc
# Certificate-only key: not in authorized_keys, accepted only through the CA.
ssh-keygen -q -t ed25519 -N '' -C termpeek-cert -f $S/id_cert
ssh-keygen -q -t ed25519 -N '' -C termpeek-ca -f /etc/ssh/user_ca
ssh-keygen -q -s /etc/ssh/user_ca -I termpeek-test -n "$USER_NAME" -V -5m:+52w $S/id_cert.pub
# Expired certificate for the expiry test.
cp $S/id_cert $S/id_cert_expired; cp $S/id_cert.pub $S/id_cert_expired.pub
ssh-keygen -q -s /etc/ssh/user_ca -I termpeek-expired -n "$USER_NAME" -V 20200101:20200102 $S/id_cert_expired.pub
H=/home/$USER_NAME/.ssh
mkdir -p $H
cat $S/id_ed25519.pub $S/id_ecdsa.pub $S/id_rsa.pub $S/id_ed25519_enc.pub > $H/authorized_keys
chown -R $USER_NAME: $H; chmod 700 $H; chmod 600 $H/authorized_keys
# Host keys: modern host gets ed25519 + ecdsa + rsa; legacy host gets its own rsa only.
ssh-keygen -A
ssh-keygen -q -t rsa -b 2048 -N '' -f /etc/ssh/legacy_rsa_key
cp /etc/ssh/ssh_host_ed25519_key.pub $S/target_host_ed25519.pub
cp /etc/ssh/ssh_host_ecdsa_key.pub $S/target_host_ecdsa.pub
cp /etc/ssh/ssh_host_rsa_key.pub $S/target_host_rsa.pub
cp /etc/ssh/legacy_rsa_key.pub $S/legacy_host_rsa.pub
cat > /etc/ssh/sshd_target <<CFG
Port 2222
# Many parallel test connections and deliberate auth failures from one
# source address: disable throttling so tests are not flaky.
MaxStartups 200
PerSourcePenalties no
HostKey /etc/ssh/ssh_host_ed25519_key
HostKey /etc/ssh/ssh_host_ecdsa_key
HostKey /etc/ssh/ssh_host_rsa_key
UsePAM yes
PasswordAuthentication yes
KbdInteractiveAuthentication yes
PubkeyAuthentication yes
TrustedUserCAKeys /etc/ssh/user_ca.pub
AuthenticationMethods any
PermitRootLogin no
MaxAuthTries 10
AllowAgentForwarding no
X11Forwarding no
PrintMotd no
Subsystem sftp internal-sftp
CFG
cat > /etc/ssh/sshd_legacy <<CFG
Port 2223
MaxStartups 200
PerSourcePenalties no
PidFile /run/sshd_legacy.pid
HostKey /etc/ssh/legacy_rsa_key
HostKeyAlgorithms ssh-rsa
PubkeyAcceptedAlgorithms +ssh-rsa
KexAlgorithms diffie-hellman-group14-sha1
Ciphers aes128-cbc,aes256-cbc
MACs hmac-sha1
UsePAM yes
PasswordAuthentication yes
KbdInteractiveAuthentication no
PubkeyAuthentication yes
PermitRootLogin no
PrintMotd no
CFG
chmod -R a+r $S
