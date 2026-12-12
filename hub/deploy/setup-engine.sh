#!/usr/bin/env bash
# Ore engine (amd2): builds orec + oredb (Rust) and orehub (Go) and runs
# `orehub engine` on the private network. Run as root:
#   ENGINE_LISTEN=10.99.0.1:7700 ENGINE_TOKEN=... bash setup-engine.sh
# ENGINE_TOKEN defaults to the one in /etc/ore-engine/env. BUILT=<dir> installs
# binaries already built (as an ordinary user) in a checkout of the same commit.
set -euo pipefail
: "${ENGINE_TOKEN:=$(sed -n 's/^ENGINE_TOKEN=//p' /etc/ore-engine/env 2>/dev/null)}"
: "${ENGINE_LISTEN:?}" "${ENGINE_TOKEN:?}"
BRANCH=${BRANCH:-main}
APP=/opt/ore
BUILD_USER=${BUILD_USER:-ubuntu}
id oreengine >/dev/null 2>&1 || useradd --system --home /var/lib/ore-engine --create-home --shell /usr/sbin/nologin oreengine
command -v bwrap >/dev/null || apt-get install -y -q bubblewrap

git config --global --add safe.directory $APP 2>/dev/null || true
if [ -d $APP/.git ]; then git -C $APP fetch -q origin $BRANCH && git -C $APP checkout -q -f -B $BRANCH origin/$BRANCH
else git clone -q -b $BRANCH https://github.com/EV-OD/ore.git $APP; fi
if [ -n "${BUILT:-}" ]; then
  # BUILT=<checkout of the same commit where orec, oredb and hub/orehub are already built>
  install -D -m 755 $BUILT/target/release/orec $APP/target/release/orec
  install -D -m 755 $BUILT/oredb/target/release/oredb $APP/oredb/target/release/oredb
  install -m 755 $BUILT/hub/orehub $APP/hub/orehub
else
  bash $APP/hub/deploy/install-go.sh
  chown -R $BUILD_USER $APP
  sudo -u $BUILD_USER bash -lc ". ~/.cargo/env && cd $APP && cargo build --release -j2 && cd oredb && cargo build --release -j2"
  # the engine needs no UI: the binary embeds the placeholder page
  sudo -u $BUILD_USER bash -lc "cd $APP/hub && /usr/local/go/bin/go build -trimpath -ldflags='-s -w' -o orehub ./cmd/orehub"
fi
install -m 755 $APP/hub/orehub /usr/local/bin/orehub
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
ExecStart=/usr/local/bin/orehub engine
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
