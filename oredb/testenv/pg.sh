#!/bin/sh
# Local PostgreSQL test cluster for oredb:
#   primary  127.0.0.1:54321   (wal_level = replica, the default)
#   standby  127.0.0.1:54322   (streaming replica, hot standby; also sends
#                                WAL onward, which is what oredb reads)
# Login: user oredb / password oredb (SCRAM), database oredb.
#
#   testenv/pg.sh up | down | status | psql-primary | psql-standby | reset
#
# Other major versions run side by side: PGVER=17 testenv/pg.sh up uses
# Homebrew's postgresql@17, the folder .pgtest17 and ports 54331 / 54332
# (port = 54321 + 10 * (version - 16)).
set -eu
PGVER=${PGVER:-16}
PGBIN=${PGBIN:-/opt/homebrew/opt/postgresql@$PGVER/bin}
PPORT=$((54321 + 10 * (PGVER - 16)))
SPORT=$((PPORT + 1))
if [ "$PGVER" = 16 ]; then SUFFIX=""; else SUFFIX="$PGVER"; fi
ROOT="$(cd "$(dirname "$0")/.." && pwd)/.pgtest$SUFFIX"
P="$ROOT/primary"; S="$ROOT/standby"
export PGPASSWORD=oredb
export LC_ALL=${LC_ALL:-en_US.UTF-8}     # macOS: postgres refuses to start without a valid locale

up() {
    mkdir -p "$ROOT"
    if [ ! -d "$P" ]; then
        echo oredb > "$ROOT/pw"
        "$PGBIN/initdb" -D "$P" -U postgres --auth-local=trust --auth-host=scram-sha-256 -E UTF8 --locale=C >/dev/null
        cat >> "$P/postgresql.conf" <<CONF
port = $PPORT
listen_addresses = '127.0.0.1'
unix_socket_directories = '$ROOT'
max_wal_senders = 10
max_replication_slots = 10
hot_standby_feedback = on
CONF
        cat >> "$P/pg_hba.conf" <<HBA
host replication oredb 127.0.0.1/32 scram-sha-256
HBA
        "$PGBIN/pg_ctl" -D "$P" -l "$ROOT/primary.log" -w start >/dev/null
        "$PGBIN/psql" -h "$ROOT" -p $PPORT -U postgres -q -c "CREATE ROLE oredb LOGIN REPLICATION PASSWORD 'oredb';" \
            -c "CREATE DATABASE oredb OWNER oredb;"
    else
        "$PGBIN/pg_ctl" -D "$P" status >/dev/null 2>&1 || "$PGBIN/pg_ctl" -D "$P" -l "$ROOT/primary.log" -w start >/dev/null
    fi
    if [ ! -d "$S" ]; then
        "$PGBIN/pg_basebackup" -h 127.0.0.1 -p $PPORT -U oredb -D "$S" -R -X stream -c fast >/dev/null
        cat >> "$S/postgresql.conf" <<CONF
port = $SPORT
hot_standby = on
CONF
    fi
    "$PGBIN/pg_ctl" -D "$S" status >/dev/null 2>&1 || "$PGBIN/pg_ctl" -D "$S" -l "$ROOT/standby.log" -w start >/dev/null
    status
}

down() {
    for d in "$S" "$P"; do
        [ -d "$d" ] && "$PGBIN/pg_ctl" -D "$d" -m fast stop >/dev/null 2>&1 || true
    done
    echo "stopped"
}

status() {
    printf "PostgreSQL $PGVER primary $PPORT: "; "$PGBIN/psql" -h 127.0.0.1 -p $PPORT -U oredb -d oredb -Atc "select 'up, wal_level=' || current_setting('wal_level')" 2>/dev/null || echo down
    printf "PostgreSQL $PGVER standby $SPORT: "; "$PGBIN/psql" -h 127.0.0.1 -p $SPORT -U oredb -d oredb -Atc "select 'up, in recovery=' || pg_is_in_recovery() || ', replay lsn=' || pg_last_wal_replay_lsn()" 2>/dev/null || echo down
}

case "${1:-status}" in
    up) up ;;
    down) down ;;
    status) status ;;
    psql-primary) shift; exec "$PGBIN/psql" -h 127.0.0.1 -p $PPORT -U oredb -d oredb "$@" ;;
    psql-standby) shift; exec "$PGBIN/psql" -h 127.0.0.1 -p $SPORT -U oredb -d oredb "$@" ;;
    reset) down; rm -rf "$ROOT"; echo "removed $ROOT" ;;
    *) echo "usage: $0 up|down|status|psql-primary|psql-standby|reset"; exit 1 ;;
esac
