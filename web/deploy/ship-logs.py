#!/usr/bin/env python3
"""Turn this machine's logs into oredb events (JSON lines on stdout).

    journalctl -o json --since -7d | ship-logs.py journald amd2 > events.jsonl
    cat /var/log/nginx/access.log*  | ship-logs.py nginx amd2   >> events.jsonl
    oredb store ingest --dir <store> < events.jsonl
    # or send them to Ore Hub:
    curl -X POST https://<hub>/api/ingest -H "Authorization: Bearer $ORE_HUB_KEY" \
         -H "Content-Type: application/x-ndjson" --data-binary @events.jsonl

Labels stay low-cardinality (host, source, unit); everything else is a field.
"""
import json
import re
import sys
from datetime import datetime

LEVELS = {0: "error", 1: "error", 2: "error", 3: "error", 4: "warn", 5: "info", 6: "info", 7: "debug"}
IP = re.compile(r"\b(\d{1,3}(?:\.\d{1,3}){3})\b")
SSH_FAIL = re.compile(r"(Failed password|Invalid user|authentication failure|Connection closed by authenticating user|Disconnected from invalid user)")
KV = re.compile(r"\b([a-zA-Z_][\w.]{0,40})=(\"[^\"]*\"|[^\s,]+)")
# nginx "combined": ip - user [time] "METHOD path proto" status bytes "referer" "agent"
NGINX = re.compile(r'^(\S+) \S+ \S+ \[([^\]]+)\] "(\S+) (\S+) [^"]*" (\d{3}) (\d+) "([^"]*)" "([^"]*)"')


def unit_of(e):
    u = e.get("_SYSTEMD_UNIT") or e.get("SYSLOG_IDENTIFIER") or "kernel"
    u = re.sub(r"\.service$", "", u)
    # session-1234.scope, user@1000 ... -> one label value each
    u = re.sub(r"^session-\d+\.scope$", "session", u)
    u = re.sub(r"@\d+$", "", u)
    return u[:40]


def journald(host):
    for line in sys.stdin:
        try:
            e = json.loads(line)
        except ValueError:
            continue
        msg = e.get("MESSAGE")
        if not isinstance(msg, str) or not msg.strip():
            continue  # binary messages come as byte lists
        unit = unit_of(e)
        f = {"level": LEVELS.get(int(e.get("PRIORITY", 6)), "info"), "identifier": e.get("SYSLOG_IDENTIFIER", unit)}
        if e.get("_PID"):
            f["pid"] = int(e["_PID"])
        m = IP.search(msg)
        if m:
            f["ip"] = m.group(1)
        if unit in ("ssh", "sshd") and SSH_FAIL.search(msg):
            f["ssh"] = "failed"
            u = re.search(r"(?:invalid user|user) (\S+)", msg)
            if u:
                f["ssh_user"] = u.group(1)
        elif unit in ("ssh", "sshd") and "Accepted" in msg:
            f["ssh"] = "accepted"
        # key=value pairs inside the message (cloudflared, beszel, ...)
        for k, v in KV.findall(msg)[:12]:
            k = k.lower()
            if k not in f and k not in ("time", "msg", "message", "labels"):
                f[k] = v.strip('"')[:200]
        print(json.dumps({
            "time": int(e["__REALTIME_TIMESTAMP"]) * 1000,  # microseconds -> ns
            "labels": {"host": host, "source": "journald", "unit": unit},
            "msg": msg[:4000],
            "fields": f,
        }))


def nginx(host):
    for line in sys.stdin:
        m = NGINX.match(line)
        if not m:
            continue
        ip, ts, method, path, status, size, ref, agent = m.groups()
        t = datetime.strptime(ts, "%d/%b/%Y:%H:%M:%S %z")
        status = int(status)
        print(json.dumps({
            "time": int(t.timestamp()) * 1_000_000_000,
            "labels": {"host": host, "source": "nginx"},
            "msg": f"{method} {path} {status}",
            "fields": {
                "level": "error" if status >= 500 else "warn" if status >= 400 else "info",
                "ip": ip, "method": method, "path": path.split("?")[0][:300], "status": status,
                "bytes": int(size), "referer": ref[:300], "agent": agent[:300],
                "bot": any(b in agent.lower() for b in ("bot", "crawl", "spider", "curl", "python", "go-http", "scan", "zgrab", "wget", "httpx", "nuclei")),
            },
        }))


if __name__ == "__main__":
    kind, host = sys.argv[1], sys.argv[2]
    {"journald": journald, "nginx": nginx}[kind](host)
