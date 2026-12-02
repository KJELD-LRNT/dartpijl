# Dartpijl

Self-hosted pool for the PDC World Darts Championship 2026/27 (11 December
2026 – 3 January 2027, Alexandra Palace). Participants pick a darts-manager
team, predict matches and answer bonus questions; the admin enters the draw
and the results. The interface is Dutch.

- Single Rust binary (axum, Askama, sqlx/SQLite), no external services.
- Registration by invite link only; admin area restricted to Tailscale.
- Optional automatic results, start times and stats from DataSportsAPI
  (free key); manual entry always works and always wins.
- Plan and scoring rules: [`docs/opzet.md`](docs/opzet.md).
- Conventions for contributors: [`CLAUDE.md`](CLAUDE.md).

## Quick start

```sh
cat > dartpijl.toml <<'TOML'
database_path = "dartpijl.db"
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

`dartpijl simulate` fills an **empty** database with a complete simulated
tournament (draw, teams, bonus answers, predictions and all 127 results)
through the normal code paths, recomputes team and prediction points with
independent SQL, and writes a Dutch report that breaks down the points of two
participants line by line for checking by hand:

```sh
dartpijl --db /tmp/sim.db simulate --participants 20 --seed 2026 --report rapport.md
dartpijl --db /tmp/sim.db serve   # browse it; the command prints an admin invite link
```

It refuses to run on a database that already has users or a tournament.

## Configuration

See [`dartpijl.example.toml`](dartpijl.example.toml). The config path is taken from
`--config`, then `$DARTPIJL_CONFIG`, then `./dartpijl.toml`.

## Install on the LXC

On Debian 12 or 13 (x86-64), as root:

```sh
curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | sudo bash
```

Run it again to update: it backs up, restore-tests the backup with the new
version, switches over and rolls back by itself when the new version doesn't
come up. Proxmox, Tailscale, Pangolin/Caddy, backups and the timeline up to
11 December: [`deploy/INSTALL.md`](deploy/INSTALL.md).

## Releases

A release is a tag. Bump `version` in `Cargo.toml`, commit, then:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

| Workflow | Runs on | Checks | Produces |
| --- | --- | --- | --- |
| [CI](.github/workflows/ci.yml) | pull requests, pushes to `main` | `cargo fmt`, `clippy -D warnings`, tests, 3 dress rehearsals (engine vs. independent SQL), `cargo audit` | – |
| [Installer](.github/workflows/installer.yml) | changes to `install.sh`, `deploy/**`, `dartpijl.example.toml` | shellcheck; package built in `rust:1-bookworm`; **matrix Debian 12 and 13**: install with `--yes`, config and admin invite, `/healthz`, `/admin` 404 on the public port and reachable on the admin port, backup + restore test as the service user, rerun recognises the version, reinstall runs backup + restore test, uninstall asks twice and keeps data | – |
| [Release](.github/workflows/release.yml) | tag `v*` (or by hand for an existing tag) | tag matches `Cargo.toml`, tests, `--version`, dress rehearsal with the release binary | GitHub Release: `dartpijl-vX.Y.Z-x86_64-debian12.tar.gz` (+ `.sha256`) and `install.sh` |

The binary is built on Debian 12 (glibc 2.36), so it runs on Debian 12 and
newer. `deploy/build.sh` does the same build locally with Docker.
