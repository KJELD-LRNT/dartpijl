# CLAUDE.md

Dartpijl is a self-hosted PDC World Darts Championship pool (WK Darts Poule
2026/27). One Rust binary, one SQLite file, server-rendered HTML. The full
plan (in Dutch) is in `docs/opzet.md`.

## Language

- **Code is English**: identifiers, comments, log messages, commit messages,
  table and column names, docs for developers.
- **The app is Dutch**: every string a participant or admin sees in the
  browser (templates, error pages, form validation messages, flash messages).
  Use informal "je/jij". Darts terms stay as players use them (set, leg, 180,
  negendarter, uitgooi, reekshoofd).

## Stack

- axum 0.8 + Askama 0.16 templates (`templates/`) + plain CSS (`static/dartpijl.css`),
  no JS build. htmx may be vendored into `static/` when needed.
- sqlx 0.9 (SQLite) with compile-time checked `query!` macros. Migrations in
  `migrations/`, embedded and run at startup.
- Timestamps are UTC unix seconds (`INTEGER`) everywhere; see `src/time_util.rs`.
- Sessions are our own `sessions` table (hashed token in an HttpOnly cookie),
  not tower-sessions. Invite tokens are stored hashed as well.
- CSRF: double-submit cookie (`src/csrf.rs`). Every form has a hidden `csrf`
  field and every POST handler calls `csrf.verify(&form.csrf)?` first.
- Templates link `/static/dartpijl.css?v={{ crate::routes::asset_version() }}` (and the same for the
  script): a content hash, cached as immutable, so an update never leaves a stale stylesheet.
- `/admin` is served on the public address and guarded by the `AdminUser`
  extractor (`is_admin`). The old Tailscale admin settings (`admin_bind`,
  `admin_subnets`, `admin_public`) are still accepted in the config, ignored
  with a warning (`Config::obsolete_settings`).

## Layout

- `src/tournament.rs`: current tournament, scoring keys + defaults, built-in
  bonus questions (seeded when a tournament is created).
- Categories: A seeds 1–8, B 9–16, C 17–24, D 25–32, E unseeded with a Tour
  Card, F qualifiers and debutants (`draw::category_for_seed`; in the CSV an
  empty seed or `E` is E, `F` is F). Migration `categories_2026` moved older
  databases over and emptied teams of tournaments that were still open.
- `src/draw.rs`: draw CSV parsing (pure) and import into players + the full
  knock-out tree (`next_match_id`). Built-in draws (`draws/*.csv`, embedded
  with `include_str!`, listed in `draw::BUILTIN`) load with one button; a
  custom CSV can be uploaded or pasted.
- `src/team.rs`, `src/bonus.rs`: validation as pure functions, plus persistence.
- `src/scoring.rs`: the scoring engine, pure functions only (team, predictions,
  bonus, ranking/tiebreak, answers derived from results). Every rule has a test.
- `src/standings.rs`: loads the engine input from the database and rewrites
  `standings_cache`; call `standings::refresh` after anything that changes points.
  `previous_rank` and `session_points` describe the latest played session
  (arrows and day winner).
- `src/results.rs`: result validation and saving; moves the winner into
  `next_match_id` and refuses changes that would break a played next match.
- `src/predictions.rs`: sessions, locking at `start_at`, joker limits; the
  home page reminder (`reminder`: unpredicted open matches of the next
  session, matches without a start time left out).
- `src/sync.rs`: automatic results. Pure decisions (`decide`, `match_player`,
  `placeholder_times`, `days_to_fetch`, `overdue_days`) with tests; the
  provider behind the `Source` trait (tests use a fake).
  Never overwrite a result with `result_source = 'admin'`. `sync_log` messages
  are shown to the admin, so they are Dutch; a repeated message only moves
  the newest line's time. HTTP 401/402/403 (`SyncError::Refused`, e.g. the trial
  ended) sets `sync_state.stopped`: automatic runs skip until a manual run works.
- `src/thesportsdb.rs`: the provider, TheSportsDB v1 (league 4554, free key
  `123`, the key sits in the URL so errors drop it). One event per day whose
  `strResult` text is parsed leniently (`parse_day_text`); ids are stable
  hashes of names and date. It has no stats (`statistics` returns `None`, so
  stored stats are kept) and only session start times (`start_is_session`:
  they fill a missing `start_at`, never replace one).
- `src/insights.rs`: upsets, most-picked players and the per-participant
  points breakdown (reuses the scoring functions).
- Visibility: other people's teams, bonus answers and `/spelers` only after the
  deadline; their predictions only once a match is locked. Enforce this in the
  handler, not the template.
- `src/simulate.rs`: `dartpijl simulate`, the dress rehearsal on an empty database,
  with an independent SQL cross-check of the points. Run it after changing
  scoring rules.
- `src/guard.rs`: in-app fail2ban (account lock after 5 failed logins, IP block
  after 20, per 15 min, in memory); attempts go into `login_log`, as do
  registrations (`registered`) and reset-link logins (`reset`). Inline
  scripts are blocked by the CSP: behaviour goes in `static/dartpijl.js`.
- Admin pages extend `templates/admin/_layout.html` (grouped side menu, like
  kwartje's settings menu); `/admin` is an overview of tiles (what needs
  attention, then status), invites and participants live on `/admin/deelnemers`.
  Invites can be revoked (`invites.revoked_at`); participants can be deleted
  (`auth::delete_user`, cascades, audit `user_deleted`, then standings refresh).
- Login: "Ingelogd blijven" gives a `session_days` cookie; without it the
  cookie lasts the browser session (12 hours on the server).
  `users.last_seen_at` is refreshed on authenticated requests (at most every
  5 minutes, `auth::user_from_parts`): "Laatst actief" for the admin.
- `src/resets.rs`: password reset links made by an admin (no e-mail): one-time,
  24 hours, newest wins, ends all sessions; `/wachtwoord/{token}`.
- `src/backup.rs`: hourly `VACUUM INTO` snapshots (`dartpijl backup` for a manual one).
- `src/routes/`: one module per screen; `routes/admin/` for the admin area.
- Times shown in and entered through the UI are Dutch local time
  (`time_util::format_dutch*`, `parse_dutch_local`); the draw CSV uses GMT.

## Conventions

- No `unwrap()`/`expect()` in handlers or library code; return `AppResult`.
  `expect` is fine in tests.
- `cargo fmt`, and `cargo clippy --all-targets -- -D warnings` must be clean.
- Locking (deadlines, match start) is enforced server-side, never only in the UI.
- Points are never stored; they are derived from results. `standings_cache`
  is only a cache.
- Admin changes to results go into `audit_log`.
- Scoring logic must be pure functions with unit tests per rule.

## Deploy and releases

- `install.sh` (Dutch prompts, like kwartje's installer) installs/updates on
  Debian 12/13: `/usr/local/bin/dartpijl`, `/etc/dartpijl/dartpijl.toml`, `/var/lib/dartpijl`.
  `deploy/INSTALL.md` is the full guide. Keep the installer workflow green when
  touching `install.sh`, `deploy/**` or `dartpijl.example.toml`.
- One listener on `bind`, behind the reverse proxy; `net::client_ip` takes the
  client IP from `X-Forwarded-For` only from `trusted_proxies`.
- Logs go to stderr; stdout is for output scripts capture (`dartpijl backup`
  prints the snapshot path).
- `dartpijl restore-test` never opens the live database; the installer runs it
  with the *new* binary before switching versions.
- Release = tag `vX.Y.Z` matching `Cargo.toml`; see the table in README.

## sqlx offline mode

`.sqlx/` holds the query metadata so builds work without a database
(`SQLX_OFFLINE=true` in CI). After changing a query or a migration run:

```sh
./scripts/sqlx-prepare.sh   # needs sqlx-cli (see the script)
```

and commit the updated `.sqlx/` files.

## Commands

```sh
cargo run -- --config dartpijl.toml serve       # local server
cargo run -- --config dartpijl.toml invite --admin   # print an admin invite link
cargo test
cargo clippy --all-targets -- -D warnings
```

For local development create `dartpijl.toml` (git-ignored) with
`cookie_secure = false`.
