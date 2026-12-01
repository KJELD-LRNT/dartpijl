#!/usr/bin/env bash
# One-time setup inside the Debian 12 LXC. Run as root.
set -euo pipefail
id oche >/dev/null 2>&1 || useradd --system --home-dir /var/lib/oche --shell /usr/sbin/nologin oche
install -d -o root -g root -m 0755 /opt/oche /etc/oche
install -d -o oche -g oche -m 0750 /var/lib/oche /var/lib/oche/backup
if [ ! -f /etc/oche/oche.toml ]; then
  install -o root -g oche -m 0640 oche.example.toml /etc/oche/oche.toml
  echo "Edit /etc/oche/oche.toml (public_url, trusted_proxies) before starting."
fi
install -o root -g root -m 0644 oche.service /etc/systemd/system/oche.service
systemctl daemon-reload
systemctl enable oche
