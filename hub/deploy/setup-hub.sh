#!/usr/bin/env bash
# Ore Hub (amd1): the Go server `orehub serve` as a systemd service, its data
# in SQLite (/var/lib/ore-hub/data/hub.db). Run as root:
#   ENGINE_URL=http://10.99.0.1:7700 ENGINE_TOKEN=... PUBLIC_URL=https://ore.example.com bash setup-hub.sh
# Builds the SPA (pnpm) and the binary (Go) as BUILD_USER (default ubuntu): about a minute.
# ENGINE_URL, ENGINE_TOKEN, PUBLIC_URL default to the values already in /etc/ore-hub/env
# (BETTER_AUTH_URL for PUBLIC_URL). BUILT=<dir> installs a binary already built.
# Moving from the Next.js Hub: the first run imports its PostgreSQL data
# (DATABASE_URL in /etc/ore-hub/env) once; CONNECTION_KEY stays, so saved passwords still open.
set -euo pipefail
envval() { sed -n "s/^$1=//p" /etc/ore-hub/env 2>/dev/null | head -1; }
: "${ENGINE_URL:=$(envval ENGINE_URL)}" "${ENGINE_TOKEN:=$(envval ENGINE_TOKEN)}"
: "${PUBLIC_URL:=$(envval PUBLIC_URL)}"; : "${PUBLIC_URL:=$(envval BETTER_AUTH_URL)}"
: "${ENGINE_URL:?}" "${ENGINE_TOKEN:?}" "${PUBLIC_URL:?}"
BRANCH=${BRANCH:-main}
APP=/opt/ore
BUILD_USER=${BUILD_USER:-ubuntu}
DATA=/var/lib/ore-hub/data

id orehub >/dev/null 2>&1 || useradd --system --home /var/lib/ore-hub --create-home --shell /usr/sbin/nologin orehub
mkdir -p /etc/ore-hub $DATA && chmod 700 /etc/ore-hub && chown orehub:orehub $DATA && chmod 750 $DATA
if [ ! -f /etc/ore-hub/env ]; then
  cat > /etc/ore-hub/env <<ENV
PORT=3000
HOSTNAME=0.0.0.0
CONNECTION_KEY=$(openssl rand -base64 32)
ORE_HOME=$APP
HUB_DATA=$DATA
ENV
fi
set_env() { grep -q "^$1=" /etc/ore-hub/env && sed -i "s|^$1=.*|$1=$2|" /etc/ore-hub/env || echo "$1=$2" >> /etc/ore-hub/env; }
set_env ENGINE_URL "$ENGINE_URL"
set_env ENGINE_TOKEN "$ENGINE_TOKEN"
set_env PUBLIC_URL "$PUBLIC_URL"
chmod 600 /etc/ore-hub/env

# --- code and build
git config --global --add safe.directory $APP 2>/dev/null || true
if [ -d $APP/.git ]; then git -C $APP fetch -q origin $BRANCH && git -C $APP checkout -q -f -B $BRANCH origin/$BRANCH
else git clone -q -b $BRANCH https://github.com/EV-OD/ore.git $APP; fi
if [ -n "${BUILT:-}" ]; then
  # BUILT=<checkout of the same commit where hub/orehub is already built (UI included)>
  install -m 755 $BUILT/hub/orehub $APP/hub/orehub
else
  bash $APP/hub/deploy/install-go.sh
  chown -R $BUILD_USER $APP
  sudo -u $BUILD_USER bash -lc "set -e; cd $APP/hub/ui && (command -v pnpm >/dev/null || corepack enable --install-directory ~/.local/bin) && export PATH=~/.local/bin:\$PATH && pnpm install --frozen-lockfile --config.confirmModulesPurge=false && pnpm build"
  sudo -u $BUILD_USER bash -lc "cd $APP/hub && /usr/local/go/bin/go build -trimpath -ldflags='-s -w' -o orehub ./cmd/orehub"
fi
install -m 755 $APP/hub/orehub /usr/local/bin/orehub
chown -R root:root $APP && chmod -R a+rX $APP

# --- data from the Next.js Hub, once
run_as_hub() { sudo -u orehub bash -c 'while IFS= read -r l; do [ -n "$l" ] && export "$l"; done; '"$1" < /etc/ore-hub/env; }
if grep -q '^DATABASE_URL=' /etc/ore-hub/env && [ ! -f $DATA/.imported ]; then
  run_as_hub 'cd /var/lib/ore-hub && orehub import-pg' && touch $DATA/.imported
fi
# the first super admin, if there is no account at all; its password goes to a root-only file
if [ -n "${ADMIN_EMAIL:-}" ]; then
  run_as_hub "orehub create-admin --if-none --email '$ADMIN_EMAIL'" > /etc/ore-hub/first-admin.new
  chmod 600 /etc/ore-hub/first-admin.new
  if [ -s /etc/ore-hub/first-admin.new ]; then mv /etc/ore-hub/first-admin.new /etc/ore-hub/first-admin.txt; else rm -f /etc/ore-hub/first-admin.new; fi
fi

cat > /etc/systemd/system/ore-hub.service <<UNIT
[Unit]
Description=Ore Hub
After=network-online.target
Wants=network-online.target

[Service]
User=orehub
WorkingDirectory=/var/lib/ore-hub
EnvironmentFile=/etc/ore-hub/env
ExecStart=/usr/local/bin/orehub serve
Restart=always
RestartSec=2
MemoryMax=300M
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
ReadWritePaths=/var/lib/ore-hub
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable ore-hub
systemctl restart ore-hub
sleep 2
systemctl is-active ore-hub
