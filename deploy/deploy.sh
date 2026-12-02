#!/usr/bin/env bash
# Hotfix without a release: build for Debian 12 and copy the binary to the
# LXC, with a backup and a restore test first. The normal way to update is
# a GitHub release plus install.sh.
#
#   deploy/deploy.sh root@dartpijl-lxc
set -euo pipefail
host="${1:?usage: deploy.sh <ssh-host>}"
cd "$(dirname "$0")/.."
deploy/build.sh
scp target/release/dartpijl "$host:/tmp/dartpijl.new"
ssh "$host" 'set -e
  chmod 0755 /tmp/dartpijl.new
  runuser -u dartpijl -- /usr/local/bin/dartpijl --config /etc/dartpijl/dartpijl.toml backup
  runuser -u dartpijl -- /tmp/dartpijl.new --config /etc/dartpijl/dartpijl.toml restore-test
  cp -p /usr/local/bin/dartpijl /usr/local/bin/dartpijl.vorige
  install -m 0755 /tmp/dartpijl.new /usr/local/bin/dartpijl && rm /tmp/dartpijl.new
  systemctl restart dartpijl
  sleep 2
  systemctl --no-pager --lines=5 status dartpijl'
