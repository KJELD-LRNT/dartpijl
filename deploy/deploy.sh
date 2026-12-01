#!/usr/bin/env bash
# Build a static binary and roll it out to the LXC.
# Usage: deploy/deploy.sh root@oche-lxc
set -euo pipefail
host="${1:?usage: deploy.sh <ssh-host>}"
cd "$(dirname "$0")/.."
CC_x86_64_unknown_linux_musl="${CC_x86_64_unknown_linux_musl:-musl-gcc}" \
  SQLX_OFFLINE=true cargo build --release --target x86_64-unknown-linux-musl
scp target/x86_64-unknown-linux-musl/release/oche "$host:/opt/oche/oche.new"
ssh "$host" 'install -m 0755 /opt/oche/oche.new /opt/oche/oche && rm /opt/oche/oche.new \
  && systemctl restart oche && sleep 1 && systemctl --no-pager --lines=5 status oche'
