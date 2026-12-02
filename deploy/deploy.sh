#!/usr/bin/env bash
# Hotfix without a release: build for Debian 12 and copy the binary to the
# LXC, with a backup and a restore test first. The normal way to update is
# a GitHub release plus install.sh.
#
#   deploy/deploy.sh root@oche-lxc
set -euo pipefail
host="${1:?usage: deploy.sh <ssh-host>}"
cd "$(dirname "$0")/.."
deploy/build.sh
scp target/release/oche "$host:/tmp/oche.new"
ssh "$host" 'set -e
  chmod 0755 /tmp/oche.new
  runuser -u oche -- /usr/local/bin/oche --config /etc/oche/oche.toml backup
  runuser -u oche -- /tmp/oche.new --config /etc/oche/oche.toml restore-test
  cp -p /usr/local/bin/oche /usr/local/bin/oche.vorige
  install -m 0755 /tmp/oche.new /usr/local/bin/oche && rm /tmp/oche.new
  systemctl restart oche
  sleep 2
  systemctl --no-pager --lines=5 status oche'
