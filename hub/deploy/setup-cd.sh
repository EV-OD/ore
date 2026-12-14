#!/usr/bin/env bash
# One-time setup on the Hub machine (amd1) for GitHub Actions deploys
# (.github/workflows/deploy-hub.yml). Run as root with the deploy key's public half:
#   DEPLOY_PUBKEY="ssh-ed25519 AAAA... github-deploy" bash setup-cd.sh
# Creates the oredeploy user. Its key can do one thing: run ore-hub-deploy
# with a commit sha, the binary on stdin. No shell, no forwarding.
set -euo pipefail
: "${DEPLOY_PUBKEY:?}"
here=$(cd "$(dirname "$0")" && pwd)

install -m 755 "$here/hub-deploy.sh" /usr/local/sbin/ore-hub-deploy

# the SSH forced command: only a sha is accepted from the client
cat > /usr/local/sbin/ore-hub-deploy-ssh <<'SH'
#!/bin/sh
case "$SSH_ORIGINAL_COMMAND" in
  *[!0-9a-f]*|"") echo "send a commit sha" >&2; exit 2 ;;
esac
exec sudo -n /usr/local/sbin/ore-hub-deploy "$SSH_ORIGINAL_COMMAND"
SH
chmod 755 /usr/local/sbin/ore-hub-deploy-ssh

id oredeploy >/dev/null 2>&1 || useradd --system --create-home --home /var/lib/oredeploy --shell /bin/sh oredeploy
echo "oredeploy ALL=(root) NOPASSWD: /usr/local/sbin/ore-hub-deploy" > /etc/sudoers.d/oredeploy
chmod 440 /etc/sudoers.d/oredeploy
visudo -cf /etc/sudoers.d/oredeploy >/dev/null

install -d -m 700 -o oredeploy -g oredeploy /var/lib/oredeploy/.ssh
echo "command=\"/usr/local/sbin/ore-hub-deploy-ssh\",restrict $DEPLOY_PUBKEY" > /var/lib/oredeploy/.ssh/authorized_keys
chown oredeploy:oredeploy /var/lib/oredeploy/.ssh/authorized_keys
chmod 600 /var/lib/oredeploy/.ssh/authorized_keys
echo "setup-cd: oredeploy can deploy with that key"
