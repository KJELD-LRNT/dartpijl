#!/usr/bin/env bash
# Regenerate the offline query metadata in .sqlx/ after changing a query or
# migration. Requires sqlx-cli:
#   cargo install sqlx-cli --no-default-features --features sqlite,rustls
set -euo pipefail
cd "$(dirname "$0")/.."
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
export DATABASE_URL="sqlite://$tmp/prepare.db"
cargo sqlx database create
cargo sqlx migrate run
cargo sqlx prepare -- --all-targets
echo "Updated .sqlx/ — commit it together with your change."
