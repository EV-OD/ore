# Test searches for the "test" organization's logs

The store holds two kinds of events:

- **Synthetic HTTP logs** (`oredb store gen`, 3,000,000 events over 7 days, 200 instances).
  Labels `service` (api, pay, auth, web, search, cart, mail, agent), `env` (prod, dev), `instance`.
  Fields `level`, `method`, `path`, `status`, `took_ms`, `user`, `trace_id`, `seq`.
  Messages look like `GET /api/orders 500 1830ms: upstream timeout`.
- **Real logs from amd2** (`ship-logs.py`, 81,719 events): journald and the nginx access log.
  Labels `host=amd2`, `source` (journald, nginx), `unit` (ssh, nginx, cloudflared, kernel, ...).
  Journald fields `level`, `identifier`, `pid`, `ip`, `ssh` (failed, accepted), `ssh_user`, plus `key=value` pairs found in the message.
  Nginx fields `level`, `ip`, `method`, `path`, `status`, `bytes`, `referer`, `agent`, `bot`.

Times below are `oredb store scan` on amd2 (2 vCPU, 1 GB RAM).

## Light: under half a second

| Time range | Search | Matches | Time | Why it is fast |
|---|---|---|---|---|
| all | `trace_id=00000000deadbeef` | 0 | 0.3 s | bloom filters skip 57 of 58 blocks |
| 30d | `{unit=ssh} ip=138.68.61.2` | 1,009 | 0.4 s | only the real-log part has that stream |
| all | `{source=nginx} status=502` | 16 | 0.08 s | 18 of 19 parts skipped |
| 7d | `{source=journald} level=error` | 2,208 | 0.4 s | one small part read |
| 7d | `{unit=ssh} ssh=failed` | 11,911 | 0.4 s | |
| all | `{source=nginx} bot=true` | 4 | 0.06 s | true/false fields match as `true` and `false` |

## Heavy: 10 to 16 seconds

| Time range | Search | Matches | Time | Rows read |
|---|---|---|---|---|
| 24h | `{service=pay, env=prod} status=503 deadlock` | 155 | 10.6 s | 2.4 M |
| 24h | `{service=api} status=500` | 1,894 | 10.9 s | 2.5 M |
| 7d | `timeout` | 29,767 | 15.8 s | 3.1 M |
| all | `GET` | 1,518,624 | 16.2 s | 3.1 M |
| all | `level=error` | 151,952 | 13.4 s | 3.1 M |
| all | `"upstream timeout"` | 29,733 | 15.0 s | 3.0 M |

The synthetic searches are slow even with labels and a 24h range: time and
stream pruning skip few blocks in the generated parts, so most of the 3 M rows
are decoded. The real-log searches are fast because their streams sit in their
own part.

## Not available yet

The Logs page only filters: exact `{label=value}`, exact `field=value`, and
words. There is no `!=`, no ranges such as `took_ms>1000`, no `or`, and no
aggregations (`stats count() by ...`, `top`, `timechart`). Those come with the
Assay query engine (todo "Assay phase 3").
