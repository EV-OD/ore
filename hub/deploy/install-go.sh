#!/usr/bin/env bash
# Installs the Go toolchain the Hub needs into /usr/local/go (run as root).
set -euo pipefail
WANT=$(sed -n 's/^go //p' "$(dirname "$0")/../go.mod")
if /usr/local/go/bin/go version 2>/dev/null | grep -q "go$WANT "; then exit 0; fi
ARCH=$(dpkg --print-architecture)   # amd64 | arm64
curl -fsSL "https://go.dev/dl/go$WANT.linux-$ARCH.tar.gz" -o /tmp/go.tgz
rm -rf /usr/local/go && tar -C /usr/local -xzf /tmp/go.tgz && rm /tmp/go.tgz
/usr/local/go/bin/go version
