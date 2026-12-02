# Oche

Self-hosted pool for the PDC World Darts Championship 2026/27 (11 December
2026 – 3 January 2027, Alexandra Palace). Participants pick a darts-manager
team, predict matches and answer bonus questions; the admin enters the draw
and the results. The interface is Dutch.

- Single Rust binary (axum, Askama, sqlx/SQLite), no external services.
- Registration by invite link only; admin area restricted to Tailscale.
- Plan and scoring rules: [`docs/opzet.md`](docs/opzet.md).
- Conventions for contributors: [`CLAUDE.md`](CLAUDE.md).

## Quick start

```sh
cat > oche.toml <<'TOML'
database_path = "oche.db"
bind = "127.0.0.1:8080"
public_url = "http://127.0.0.1:8080"
admin_subnets = ["127.0.0.0/8"]
cookie_secure = false
TOML

cargo run -- invite --admin   # prints a registration link for the first admin
cargo run -- serve
```

Open the printed link, create the account, then go to `/admin` to create
invite links for participants.

## Dress rehearsal

`oche simulate` fills an **empty** database with a complete simulated
tournament (draw, teams, bonus answers, predictions and all 127 results)
through the normal code paths, recomputes team and prediction points with
independent SQL, and writes a Dutch report that breaks down the points of two
participants line by line for checking by hand:

```sh
oche --db /tmp/sim.db simulate --participants 20 --seed 2026 --report rapport.md
oche --db /tmp/sim.db serve   # browse it; the command prints an admin invite link
```

It refuses to run on a database that already has users or a tournament.

## Configuration

See [`oche.example.toml`](oche.example.toml). The config path is taken from
`--config`, then `$OCHE_CONFIG`, then `./oche.toml`.

## Deployment (Proxmox LXC)

1. Debian 12 unprivileged LXC (1 vCPU, 512 MB, 4 GB).
2. Copy `deploy/oche.service`, `deploy/install.sh` and `oche.example.toml` to
   the LXC and run `install.sh` as root; edit `/etc/oche/oche.toml`.
3. On the (Linux) dev machine: `apt install musl-tools` and
   `rustup target add x86_64-unknown-linux-musl`, then
   `deploy/deploy.sh root@<lxc>` builds a static binary, copies it and
   restarts the service.
4. Reverse proxy (Pangolin/Caddy) → `http://<lxc>:8080`, TLS at the proxy.
   Put the proxy IP in `trusted_proxies`. Block `/admin` at the proxy as well;
   admins reach the LXC directly over Tailscale.
5. Monitor `GET /healthz`.

Backups: daily PBS snapshot of the LXC, plus an hourly `VACUUM INTO` snapshot
in `backup_dir` (default `/var/lib/oche/backup`, newest 48 kept). `oche backup`
writes one on demand. To restore: stop the service, copy a snapshot over
`oche.db` (remove `oche.db-wal`/`-shm`), start the service.
