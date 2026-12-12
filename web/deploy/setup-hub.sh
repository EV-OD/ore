#!/usr/bin/env bash
# Ore Hub web server (amd1): PostgreSQL + the Next.js app as a systemd service.
# Run as root. Secrets are generated here, kept in /etc/ore-hub/env (root, 0600).
#   ENGINE_URL=http://10.99.0.1:7700 ENGINE_TOKEN=... PUBLIC_URL=https://ore.example.com bash setup-hub.sh
set -euo pipefail
: "${ENGINE_URL:?}" "${ENGINE_TOKEN:?}" "${PUBLIC_URL:?}"
BRANCH=${BRANCH:-main}
APP=/opt/ore

id orehub >/dev/null 2>&1 || useradd --system --home /var/lib/ore-hub --create-home --shell /usr/sbin/nologin orehub

# --- database
systemctl enable --now postgresql
mkdir -p /etc/ore-hub && chmod 700 /etc/ore-hub
if [ ! -f /etc/ore-hub/env ]; then
  DBPW=$(openssl rand -hex 24)
  sudo -u postgres psql -qc "CREATE ROLE orehub LOGIN PASSWORD '$DBPW'" 2>/dev/null || sudo -u postgres psql -qc "ALTER ROLE orehub PASSWORD '$DBPW'"
  sudo -u postgres psql -lqt | cut -d'|' -f1 | grep -qw orehub || sudo -u postgres createdb -O orehub orehub
  cat > /etc/ore-hub/env <<ENV
NODE_ENV=production
PORT=3000
HOSTNAME=0.0.0.0
DATABASE_URL=postgres://orehub:$DBPW@127.0.0.1:5432/orehub
BETTER_AUTH_SECRET=$(openssl rand -hex 32)
BETTER_AUTH_URL=$PUBLIC_URL
CONNECTION_KEY=$(openssl rand -base64 32)
ORE_HOME=$APP
HUB_DATA=/var/lib/ore-hub/data
ENGINE_URL=$ENGINE_URL
ENGINE_TOKEN=$ENGINE_TOKEN
ENV
  chmod 600 /etc/ore-hub/env
fi
sed -i "s|^ENGINE_URL=.*|ENGINE_URL=$ENGINE_URL|; s|^ENGINE_TOKEN=.*|ENGINE_TOKEN=$ENGINE_TOKEN|; s|^BETTER_AUTH_URL=.*|BETTER_AUTH_URL=$PUBLIC_URL|" /etc/ore-hub/env

# --- code
git config --global --add safe.directory $APP 2>/dev/null || true
if [ -d $APP/.git ]; then git -C $APP fetch -q origin $BRANCH && git -C $APP checkout -q -B $BRANCH origin/$BRANCH
else git clone -q -b $BRANCH https://github.com/EV-OD/ore.git $APP; fi
chown -R orehub:orehub $APP

# --- build (1 GB RAM: swap does the rest)
cd $APP/web
# SKIP_BUILD=1 reuses the last build (it takes about 30 minutes here)
asuser() { sudo -u orehub bash -c 'while IFS= read -r l; do [ -n "$l" ] && export "$l"; done; '"$1" < /etc/ore-hub/env; }
if [ -z "${SKIP_BUILD:-}" ]; then
  asuser 'pnpm install --frozen-lockfile --config.confirmModulesPurge=false && NODE_OPTIONS=--max-old-space-size=2560 pnpm build'
fi
asuser 'pnpm db:push'
cp -r public .next/standalone/ 2>/dev/null || true
cp -r .next/static .next/standalone/.next/
# the first super admin (only if there is no user yet); its password goes to a root-only file
sudo -u orehub bash -c 'while IFS= read -r l; do [ -n "$l" ] && export "$l"; done; cd "$0" && pnpm exec tsx --conditions=react-server scripts/create-admin.ts "$1"' $APP/web "${ADMIN_EMAIL:-admin@example.com}" < /etc/ore-hub/env > /etc/ore-hub/first-admin.new || true
chmod 600 /etc/ore-hub/first-admin.new
# keep the earlier file when no admin was created this time
if [ -s /etc/ore-hub/first-admin.new ]; then mv /etc/ore-hub/first-admin.new /etc/ore-hub/first-admin.txt; else rm -f /etc/ore-hub/first-admin.new; fi

cat > /etc/systemd/system/ore-hub.service <<UNIT
[Unit]
Description=Ore Hub website
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
User=orehub
WorkingDirectory=$APP/web/.next/standalone
EnvironmentFile=/etc/ore-hub/env
ExecStart=/usr/bin/node server.js
Restart=always
MemoryMax=700M
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths=/var/lib/ore-hub
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable ore-hub
systemctl restart ore-hub
sleep 3
systemctl is-active ore-hub
