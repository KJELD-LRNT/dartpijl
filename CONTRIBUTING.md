# Contributing to Dartpijl

Thanks for your interest in Dartpijl! This page explains how issues and pull
requests are handled.

## Ground rules

- **Dartpijl stays small.** It runs one darts pool: teams, predictions, bonus
  questions and standings for the PDC World Championship. If an idea is a big
  step outside that, open an issue to discuss it before you write code.
- **The UI is Dutch, the project is English.** Everything a participant or
  admin sees in the browser is Dutch, informal (*je/jij*). Code, comments,
  commits, issues and documentation are in English. Issues in Dutch are fine too.
- **Never share real data.** Use the dress rehearsal (`dartpijl simulate`) for
  screenshots, logs and tests. No participants' names or e-mail addresses, and
  never an API key.
- Be kind. See the [code of conduct](CODE_OF_CONDUCT.md).

## Issues

Open an issue on the [Issues page](https://github.com/KJELD-LRNT/dartpijl/issues)
for a bug or an idea. For a bug, include the version (`dartpijl --version`), what
you did, what you expected and what happened. A security problem goes through a
private report instead, see [SECURITY.md](SECURITY.md).

During the tournament (11 December – 3 January) bugs that affect points or
locking come first.

## Pull requests

1. For anything bigger than a small fix, comment on an issue first so we can
   agree on the approach.
2. Fork, create a branch, and keep the change focused. One topic per pull
   request.
3. Run the same checks as CI:
   ```sh
   cargo fmt
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
4. Changed a scoring rule? Also run a dress rehearsal:
   `cargo run -- --db /tmp/sim.db simulate --participants 20 --seed 2026`.
5. Touched `install.sh`, `deploy/**` or `dartpijl.example.toml`? The installer
   workflow must stay green.

### Rules the code relies on

These are checked in review, and many of them by tests (the full list is in
[CLAUDE.md](CLAUDE.md)):

- **Points are never stored.** They are derived from results; `standings_cache`
  is only a cache. Call `standings::refresh` after anything that changes points.
- **Scoring is pure functions** in `src/scoring.rs`, with a unit test per rule.
- **Locking is enforced on the server**: team and bonus deadlines, and each
  match at its start time. Visibility of other people's choices too.
- **A result entered by the admin is never overwritten** by the automatic sync,
  and admin changes to results go into `audit_log`.
- **No `unwrap()`/`expect()`** in handlers or library code; return `AppResult`.
- **Every POST** checks the CSRF token first. No inline scripts or styles (the
  Content Security Policy blocks them); behaviour goes in `static/dartpijl.js`.
- **Timestamps** are UTC unix seconds; the UI shows Dutch local time.
- **Migrations** are append-only. Never edit a released migration file; add a
  new one. After changing a query or a migration, run
  `scripts/sqlx-prepare.sh` and commit `.sqlx/`.

## License

By contributing you agree that your contribution is licensed under the
[GNU AGPL v3.0 or later](LICENSE), the license of the project.
