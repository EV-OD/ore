#!/bin/bash
# A hot standby of pg-primary: copy it once, then follow its WAL.
set -e
D=/var/lib/postgresql/data/pgdata
if [ ! -s "$D/PG_VERSION" ]; then
  until pg_basebackup -h pg-primary -U oredb -D "$D" -R -X stream; do sleep 2; rm -rf "$D"; done
  chmod 700 "$D"
fi
exec postgres -D "$D" -c hot_standby=on
