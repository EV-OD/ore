#!/bin/bash
# let the standby (and oredb) open replication connections over the network
echo "host replication all all scram-sha-256" >> "$PGDATA/pg_hba.conf"
