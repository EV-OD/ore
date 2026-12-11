#!/usr/bin/env bash
# Ore engine (amd2): builds orec + oredb and runs the engine service on the
# private network. Run as root:
#   ENGINE_LISTEN=10.99.0.1:7700 ENGINE_TOKEN=... bash setup-engine.sh
set -euo pipefail
: "${ENGINE_LISTEN:?}" "${ENGINE_TOKEN:?}"
BRANCH=${BRANCH:-main}
APP=/opt/ore
id oreengine >/dev/null 2>&1 || useradd --system --home /var/lib/ore-engine --create-home --shell /usr/sbin/nologin oreengine

git config --global --add safe.directory $APP 2>/dev/null || true
if [ -d $APP/.git ]; then git -C $APP fetch -q origin $BRANCH && git -C $APP checkout -q -B $BRANCH origin/$BRANCH
else git clone -q -b $BRANCH https://github.com/EV-OD/ore.git $APP; fi

# binaries are built by an ordinary user with rustup (BUILD_USER, default ubuntu)
BUILD_USER=${BUILD_USER:-ubuntu}
chown -R $BUILD_USER $APP
sudo -u $BUILD_USER bash -lc ". ~/.cargo/env && cd $APP && cargo build --release -j2 && cd oredb && cargo build --release -j2"
# the engine bundle: one file, no dependencies
if [ ! -f $APP/web/dist/engine.mjs ] || [ $APP/web/src/engine -nt $APP/web/dist/engine.mjs ]; then
  sudo -u $BUILD_USER bash -lc "cd $APP/web && npx -y esbuild@0.25 src/engine/server.ts --bundle --platform=node --target=node18 --format=esm --outfile=dist/engine.mjs"
fi
chown -R root:root $APP && chmod -R a+rX $APP

mkdir -p /etc/ore-engine && chmod 700 /etc/ore-engine
cat > /etc/ore-engine/env <<ENV
ENGINE_LISTEN=$ENGINE_LISTEN
ENGINE_TOKEN=$ENGINE_TOKEN
ORE_HOME=$APP
HUB_DATA=/var/lib/ore-engine/data
PATH=/usr/local/bin:/usr/bin:/bin
ENV
chmod 600 /etc/ore-engine/env

cat > /etc/systemd/system/ore-engine.service <<UNIT
[Unit]
Description=Ore engine (orec + oredb jobs for Ore Hub)
After=network-online.target wg-quick@wg0.service
Wants=network-online.target

[Service]
User=oreengine
WorkingDirectory=/var/lib/ore-engine
EnvironmentFile=/etc/ore-engine/env
ExecStart=/usr/bin/node $APP/web/dist/engine.mjs
Restart=always
RestartSec=2
MemoryMax=700M
TasksMax=400
NoNewPrivileges=yes
ProtectSystem=strict
ReadWritePaths=/var/lib/ore-engine /tmp

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable ore-engine
systemctl restart ore-engine
sleep 2
systemctl is-active ore-engine
