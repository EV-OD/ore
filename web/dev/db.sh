#!/bin/sh
# Local PostgreSQL for Ore Hub's own data (users, orgs, connections).
#   dev/db.sh start | stop | status | psql
set -e
export LC_ALL=${LC_ALL:-C}
PGVER=${PGVER:-16}
PGBIN=${PGBIN:-/opt/homebrew/opt/postgresql@$PGVER/bin}
ROOT=$(cd "$(dirname "$0")/.." && pwd)
D="$ROOT/.pgdata"
PORT=${HUB_PGPORT:-54400}
case "$1" in
  start)
    if [ ! -d "$D" ]; then
      "$PGBIN/initdb" -D "$D" -U postgres --auth-local=trust --auth-host=scram-sha-256 -E UTF8 --locale=C >/dev/null
      echo "port = $PORT" >> "$D/postgresql.conf"
      echo "listen_addresses = '127.0.0.1'" >> "$D/postgresql.conf"
      echo "unix_socket_directories = '$D'" >> "$D/postgresql.conf"
      "$PGBIN/pg_ctl" -D "$D" -l "$D/log" -w start >/dev/null
      "$PGBIN/psql" -h "$D" -p $PORT -U postgres -q -c "CREATE ROLE orehub LOGIN PASSWORD 'orehub';" -c "CREATE DATABASE orehub OWNER orehub;"
    else
      "$PGBIN/pg_ctl" -D "$D" -l "$D/log" -w start >/dev/null
    fi
    echo "Ore Hub database on 127.0.0.1:$PORT (postgres://orehub:orehub@127.0.0.1:$PORT/orehub)" ;;
  stop) "$PGBIN/pg_ctl" -D "$D" -w stop >/dev/null; echo stopped ;;
  status) "$PGBIN/pg_ctl" -D "$D" status ;;
  psql) shift; exec "$PGBIN/psql" -h "$D" -p $PORT -U orehub -d orehub "$@" ;;
  *) echo "usage: dev/db.sh start|stop|status|psql"; exit 1 ;;
esac
