#!/usr/bin/env bash
# Put a snapshot back as the live database.
#
#   /usr/local/lib/dartpijl/restore.sh /var/lib/dartpijl/backup/dartpijl-20261215-180000.db
#
# Checks the snapshot with `dartpijl restore-test` first, keeps the current
# database aside, and restarts the service. Run as root.
set -Eeuo pipefail

SNAPSHOT="${1:-}"
DATA=/var/lib/dartpijl
DB=$DATA/dartpijl.db
CONFIG=/etc/dartpijl/dartpijl.toml
BIN=/usr/local/bin/dartpijl

die() { printf '✗ %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || die "Draai dit als root."
[ -n "$SNAPSHOT" ] || die "Gebruik: $0 <snapshot.db>   (zie ls $DATA/backup/)"
[ -f "$SNAPSHOT" ] || die "Bestand niet gevonden: $SNAPSHOT"

echo "Hersteltest van $SNAPSHOT…"
runuser -u dartpijl -- "$BIN" --config "$CONFIG" restore-test --file "$SNAPSHOT" || die "Hersteltest mislukt; er is niets veranderd."

# Take one more snapshot of the current state, just in case.
runuser -u dartpijl -- "$BIN" --config "$CONFIG" backup >/dev/null || echo "! Extra back-up van de huidige staat mislukt"

systemctl stop dartpijl.service
aside="$DB.voor-herstel-$(date +%Y%m%d-%H%M%S)"
[ -f "$DB" ] && mv "$DB" "$aside"
rm -f "$DB-wal" "$DB-shm"
install -o dartpijl -g dartpijl -m 0640 "$SNAPSHOT" "$DB"
systemctl start dartpijl.service

for _ in $(seq 1 20); do
  if systemctl is-active --quiet dartpijl.service; then
    echo "✓ Hersteld uit $SNAPSHOT. De vorige database staat als $aside."
    exit 0
  fi
  sleep 1
done
journalctl -u dartpijl.service -n 30 --no-pager || true
die "Dartpijl start niet na het herstel. De vorige database staat als $aside."
