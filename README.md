<div align="center">

<img src="docs/logo.svg" alt="" width="96" height="96">

# Dartpijl

**A self-hosted pool for the PDC World Darts Championship.**<br>
Pick a team, predict the matches, and watch the standings move every session.

[![CI](https://img.shields.io/github/actions/workflow/status/KJELD-LRNT/dartpijl/ci.yml?branch=main&label=CI)](https://github.com/KJELD-LRNT/dartpijl/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/KJELD-LRNT/dartpijl?sort=semver)](https://github.com/KJELD-LRNT/dartpijl/releases/latest)
[![License: AGPL-3.0](https://img.shields.io/badge/license-AGPL--3.0-blue)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-stable-orange?logo=rust)](https://www.rust-lang.org)
[![UI: Nederlands](https://img.shields.io/badge/UI-Nederlands-ff4b45)](#a-dutch-app)

[Features](#features) · [Screenshots](#screenshots) · [Get started](#get-started) · [Documentation](#documentation) · [Contributing](#contributing)

<br>

<img src="docs/screenshots/home-desktop.webp" alt="The Dartpijl standings: day winner of the latest session, and the leaderboard with team, prediction and bonus points and arrows for the change since the previous session" width="900">

</div>

## What is Dartpijl?

Every December a group of friends, colleagues or a darts club runs a pool on
the World Championship at Alexandra Palace. Usually that's a spreadsheet, and
someone spends the holidays typing in results.

Dartpijl does it for you:

- **Pick a team.** Twelve players, two from each category (top-8 seeds down to
  qualifiers and debutants), plus a captain. Underdogs score more.
- **Predict the matches.** The winner and, if you dare, the exact set score.
  One joker per round doubles a match.
- **Answer the bonus questions.** The world champion, the finalists, the total
  number of 180s, the highest checkout, will there be a nine-darter?
- **Follow the standings.** Results come in automatically, points are worked
  out for you, and after every session there's a day winner.

It runs as **a single binary with an SQLite database** on your own server, such
as a small Proxmox LXC. Participants join by invite link only.

> The name: a *dartpijl* is a dart, the arrow you throw.

The 2026/27 edition runs from 11 December 2026 to 3 January 2027 (128 players,
127 matches).

## Features

<table>
<tr>
<td width="50%" valign="top">

### 🎯 Team
- 12 players in six categories, 2 per category, plus a captain
- Points per round a player survives, from 5 (round 1) to 60 (the title)
- Seeds in four groups of 8 (1–8, 9–16, 17–24, 25–32), then unseeded Tour Card holders and qualifiers
- Category factor ×1 to ×3, captain ×3 (×4 from the quarter-finals)
- Teams lock at the first match; other teams become visible after that

</td>
<td width="50%" valign="top">

### 🔮 Predictions
- Per match: the winner (2 points) and the exact set score (+3)
- One joker per round doubles a match
- Every match locks the moment it starts, enforced on the server
- Others' predictions show once a match is locked

</td>
</tr>
<tr>
<td valign="top">

### ⭐ Bonus questions
- World champion, finalists, the biggest surprise in the quarter-finals
- Total 180s (closest, or within 25), highest checkout, a nine-darter
- A round question set by the admin
- Answers that follow from the results are filled in automatically

</td>
<td valign="top">

### 📊 Standings and insights
- Live standings with arrows for the change since the previous session
- A day winner after every afternoon and evening session
- A points breakdown per participant, line by line
- Most-picked players, upsets, and the full bracket

</td>
</tr>
<tr>
<td valign="top">

### ⚡ Automatic results
- Start times, results, 180s, highest checkout and averages from
  [DataSportsAPI](https://datasportsapi.com) (free key, 100 requests a day)
- Every 20 minutes, within the free quota
- A result you enter yourself always wins and is never overwritten
- Works without a key too: the admin enters results in a phone-friendly form

</td>
<td valign="top">

### 🔐 Security and data safety
- Invite-only registration, argon2 passwords, CSRF protection
- Built-in login protection: account lockout after 5 failures, IP block after
  20, rate limiting, a log of every attempt (works behind a reverse proxy)
- Strict Content Security Policy, HSTS, no inline scripts
- Admin area only over Tailscale; changes to results go into an audit log
- Hourly backups, automatic restore tests, safe updates with rollback

</td>
</tr>
</table>

The scoring rules are adjustable per tournament until the deadline, and points
are never stored: they are always derived from the results, so a corrected
result fixes everyone's points at once.

## Screenshots

<table>
<tr>
<td width="50%"><img src="docs/screenshots/deelnemer-desktop.webp" alt="A participant's page: rank, total, and the points per team player"></td>
<td width="50%"><img src="docs/screenshots/voorspellen-desktop.webp" alt="Predictions: winner, set score and joker per match, grouped by session"></td>
</tr>
<tr>
<td align="center"><sub>A participant's points, player by player</sub></td>
<td align="center"><sub>Predictions per session, with a joker</sub></td>
</tr>
<tr>
<td><img src="docs/screenshots/spelers-desktop.webp" alt="Most-picked players with category, share of teams and status"></td>
<td><img src="docs/screenshots/schema-desktop.webp" alt="The bracket per round with start times"></td>
</tr>
<tr>
<td align="center"><sub>Most-picked players</sub></td>
<td align="center"><sub>The bracket with start times</sub></td>
</tr>
</table>

<p align="center">
  <img src="docs/screenshots/home-phone.webp" alt="The standings on a phone" width="240">
  <img src="docs/screenshots/team-phone.webp" alt="Picking a team on a phone" width="240">
  <img src="docs/screenshots/voorspellen-phone.webp" alt="Predicting on a phone" width="240">
  <br><sub>On a phone: a tab bar at the bottom, made for the sofa</sub>
</p>

All screenshots come from the built-in dress rehearsal (`dartpijl simulate`).
The participants and players in them are made up.

## Get started

### Try it locally

You need [Rust](https://rustup.rs) (stable). SQLite is bundled, so there is
nothing else to install.

```sh
git clone https://github.com/KJELD-LRNT/dartpijl.git && cd dartpijl
cat > dartpijl.toml <<'TOML'
database_path = "dartpijl.db"
bind = "127.0.0.1:8080"
public_url = "http://127.0.0.1:8080"
admin_subnets = ["127.0.0.0/8"]
cookie_secure = false
TOML
cargo run -- invite --admin   # prints a registration link for the first admin
cargo run -- serve            # http://127.0.0.1:8080
```

Open the printed link, create the account, then go to `/admin`: create the
tournament, load the built-in 2026/27 draw with one click (or upload your own
CSV), and create invite links for participants.

Want to see a finished tournament? The dress rehearsal fills an **empty**
database with a draw, teams, predictions and all 127 results, checks every
point against independent SQL, and writes a Dutch report:

```sh
cargo run -- --db /tmp/sim.db simulate --participants 20 --seed 2026 --report rapport.md
cargo run -- --db /tmp/sim.db serve   # the command prints an admin invite link
```

### Run it for real

On Debian 12 or 13 (x86-64), as root:

```sh
curl -fsSL https://raw.githubusercontent.com/KJELD-LRNT/dartpijl/main/install.sh | sudo bash
```

The installer:

- checks the system
- lets you pick a release, verified by checksum
- asks how Dartpijl is reached (Pangolin/Newt on the same machine, or a reverse proxy elsewhere)
- asks for the DataSportsAPI key (optional, hidden input)
- creates the first admin

Run it again to update, also in the middle of the tournament. It makes a
backup, restore-tests that backup with the new version, switches over, and
rolls back by itself if the new version doesn't come up. Your data in
`/var/lib/dartpijl` stays where it is.

The [installation guide](deploy/INSTALL.md) covers:

- an unprivileged **Proxmox LXC** with a systemd service
- public access through **Pangolin** (without SSO) or **Caddy**, and the admin area over **Tailscale**
- the built-in login protection, and hooking fail2ban or CrowdSec on the proxy into it
- automatic results, backups, restore, updates and rollback
- a timeline up to the first match on 11 December

## A Dutch app

Dartpijl is made for Dutch pools. The interface is in **Dutch**, informal
(*je/jij*), with darts terms as players use them: *set*, *leg*, *180*,
*negendarter*, *uitgooi*, *reekshoofd*. Times are shown in Dutch time; the draw
uses GMT like the PDC.

The code, the documentation and the issue tracker are in English, so anyone can
read along and contribute.

## How it is built

| | |
| --- | --- |
| **Backend** | Rust, [Axum](https://github.com/tokio-rs/axum), Tokio |
| **Database** | SQLite (WAL) via [sqlx](https://github.com/launchbadge/sqlx), with compile-time checked queries and embedded migrations |
| **Frontend** | [Askama](https://github.com/askama-rs/askama) templates, plain CSS and one small script, all embedded in the binary; no JavaScript build |
| **Results** | [DataSportsAPI](https://datasportsapi.com) behind a trait, with pure sync decisions |
| **Scoring** | pure functions with a unit test per rule, plus a dress rehearsal that checks the engine against independent SQL |
| **Tests** | 100+ unit and integration tests; CI runs fmt, clippy, tests, three dress rehearsals and `cargo audit` |

### Releases

A release is a tag. Bump `version` in `Cargo.toml`, commit, then:

```sh
git tag v0.1.0 && git push origin v0.1.0
```

| Workflow | Runs on | Checks | Produces |
| --- | --- | --- | --- |
| [CI](.github/workflows/ci.yml) | pull requests, pushes to `main` | `cargo fmt`, `clippy -D warnings`, tests, 3 dress rehearsals (engine vs. independent SQL), `cargo audit` | – |
| [Installer](.github/workflows/installer.yml) | changes to `install.sh`, `deploy/**`, `dartpijl.example.toml` | shellcheck; package built in `rust:1-bookworm`; **matrix Debian 12 and 13**: install with `--yes` and interactively, config and admin, `/healthz`, `/admin` 404 on the public port and reachable on the admin port, backup + restore test, rerun and reinstall, uninstall keeps data | – |
| [Release](.github/workflows/release.yml) | tag `v*` (or by hand for an existing tag) | tag matches `Cargo.toml`, tests, `--version`, dress rehearsal with the release binary | GitHub Release: `dartpijl-vX.Y.Z-x86_64-debian12.tar.gz` (+ `.sha256`) and `install.sh` |

The binary is built on Debian 12 (glibc 2.36), so it runs on Debian 12 and
newer. `deploy/build.sh` does the same build locally with Docker.

## Documentation

- **[Installation guide](deploy/INSTALL.md):** server setup, public and admin access, login protection, automatic results, backups, updates
- **[Plan and scoring rules](docs/opzet.md)** (Dutch): the game, the points, the data model
- **[Configuration](dartpijl.example.toml):** every setting, with comments
- **[Conventions](CLAUDE.md):** code layout and rules for contributors

## Contributing

Bug reports, ideas and pull requests are welcome. Read
[CONTRIBUTING.md](CONTRIBUTING.md) first.

- 🐞 **Found a bug?** [Open an issue](https://github.com/KJELD-LRNT/dartpijl/issues/new)
- 💡 **Have an idea?** [Suggest it in an issue](https://github.com/KJELD-LRNT/dartpijl/issues/new)
- 🔒 **Found a security problem?** Please don't open an issue. See [SECURITY.md](SECURITY.md).

This project follows a [code of conduct](CODE_OF_CONDUCT.md).

Dartpijl is not affiliated with the PDC. Player names and results come from the
draw you import and from DataSportsAPI.

## License

Dartpijl is free software under the **[GNU Affero General Public License v3.0 or
later](LICENSE)**. You may use, change and share it. If you offer a modified
version to others over a network, you must make your source available to them.
Every page links to the source for this reason.

Bundled third-party files keep their own licenses:

- Barlow Condensed: [SIL Open Font License 1.1](static/fonts/OFL.txt)
