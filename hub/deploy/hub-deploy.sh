#!/usr/bin/env bash
# Installs a new orehub binary on the Hub machine (amd1) and restarts it.
# Installed as /usr/local/sbin/ore-hub-deploy by setup-cd.sh; GitHub Actions
# runs it over SSH as the oredeploy user (sudo, this script only):
#   ssh oredeploy@hub <commit sha> < orehub
# Reads the binary from stdin, checks it runs, moves /opt/ore to the same
# commit (std/ and examples/ for ORE_HOME), restarts ore-hub and waits for it
# to answer. If it doesn't, the previous binary goes back.
set -euo pipefail
sha=${1:-}
[[ $sha =~ ^[0-9a-f]{7,40}$ ]] || { echo "usage: ore-hub-deploy <commit sha> < orehub" >&2; exit 2; }
APP=/opt/ore
BIN=/usr/local/bin/orehub
NEW=$(mktemp /var/tmp/orehub.XXXXXX)
trap 'rm -f "$NEW"' EXIT

head -c 200000000 > "$NEW" # 200 MB at most
chmod 755 "$NEW"
out=$("$NEW" 2>&1 || true) # with no arguments orehub prints its usage and exits 2
if [[ $out != usage:\ orehub* ]]; then
  echo "deploy: the uploaded file is not an orehub binary for this machine" >&2
  exit 1
fi

git config --global --add safe.directory $APP 2>/dev/null || true
git -C $APP fetch -q origin "$sha" 2>/dev/null || git -C $APP fetch -q origin
git -C $APP checkout -q -f "$sha"
chown -R root:root $APP && chmod -R a+rX $APP

port=$(sed -n 's/^PORT=//p' /etc/ore-hub/env | head -1)
up() {
  for _ in $(seq 1 30); do
    curl -fsS -o /dev/null "http://127.0.0.1:${port:-3000}/api/setup" && return 0
    sleep 1
  done
  return 1
}

cp -p $BIN $BIN.prev 2>/dev/null || true
install -m 755 "$NEW" $BIN
systemctl restart ore-hub
if up; then
  echo "deploy: ore-hub is running $sha"
  exit 0
fi
echo "deploy: ore-hub did not come up with $sha; putting the previous binary back" >&2
journalctl -u ore-hub -n 20 --no-pager >&2 || true
if [ -f $BIN.prev ]; then
  install -m 755 $BIN.prev $BIN
  systemctl restart ore-hub
  up && echo "deploy: rolled back" >&2
fi
exit 1
