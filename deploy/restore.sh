#!/usr/bin/env bash
# Put a snapshot back as the live database.
#
#   /usr/local/lib/oche/restore.sh /var/lib/oche/backup/oche-20261215-180000.db
#
# Checks the snapshot with `oche restore-test` first, keeps the current
# database aside, and restarts the service. Run as root.
set -Eeuo pipefail

SNAPSHOT="${1:-}"
DATA=/var/lib/oche
DB=$DATA/oche.db
CONFIG=/etc/oche/oche.toml
BIN=/usr/local/bin/oche

die() { printf '✗ %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "Draai dit als root."
[ -n "$SNAPSHOT" ] || die "Gebruik: $0 <snapshot.db>   (zie ls $DATA/backup/)"
[ -f "$SNAPSHOT" ] || die "Bestand niet gevonden: $SNAPSHOT"

echo "Hersteltest van $SNAPSHOT…"
runuser -u oche -- "$BIN" --config "$CONFIG" restore-test --file "$SNAPSHOT" || die "Hersteltest mislukt; er is niets veranderd."

# Take one more snapshot of the current state, just in case.
runuser -u oche -- "$BIN" --config "$CONFIG" backup >/dev/null || echo "! Extra back-up van de huidige staat mislukt"

systemctl stop oche.service
aside="$DB.voor-herstel-$(date +%Y%m%d-%H%M%S)"
[ -f "$DB" ] && mv "$DB" "$aside"
rm -f "$DB-wal" "$DB-shm"
install -o oche -g oche -m 0640 "$SNAPSHOT" "$DB"
systemctl start oche.service

for _ in $(seq 1 20); do
  if systemctl is-active --quiet oche.service; then
    echo "✓ Hersteld uit $SNAPSHOT. De vorige database staat als $aside."
    exit 0
  fi
  sleep 1
done
journalctl -u oche.service -n 30 --no-pager || true
die "Oche start niet na het herstel. De vorige database staat als $aside."
