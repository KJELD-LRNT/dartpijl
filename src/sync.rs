//! Automatic results, provider-neutral.
//!
//! Every run fetches the fixtures of a few days, links them to our players
//! and matches by name, and then per match: updates the start time, locks
//! predictions once a match is in progress, and saves finished results with
//! their stats when the provider has them. A result entered by an admin is
//! never overwritten. The provider is TheSportsDB (`crate::thesportsdb`).
//!
//! The decisions are pure functions (tested below); the provider sits
//! behind [`Source`] so tests use a fake. Messages written to `sync_log` are
//! shown to the admin and therefore Dutch.

use std::collections::{HashMap, HashSet};
use std::future::Future;

use serde::Deserialize;
use sqlx::SqlitePool;
use time::OffsetDateTime;

use crate::results::{self, ResultError, ResultInput, ResultSource, StatInput};
use crate::time_util::now;
use crate::{standings, tournament};

/// Below this many remaining calls the sync pauses until the quota resets.
const MIN_REMAINING: i64 = 8;

// ---------------------------------------------------------------------------
// Provider data
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ApiPlayer {
    pub id: i64,
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiFixture {
    pub id: i64,
    /// `notstarted`, `inprogress`, `finished`, `canceled`, …
    pub status: String,
    pub start_at: Option<i64>,
    /// `start_at` is the start of the session, not of this match: only
    /// used when we have no start time at all.
    pub start_is_session: bool,
    pub round: String,
    pub home: ApiPlayer,
    pub away: ApiPlayer,
    pub home_score: Option<i64>,
    pub away_score: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ApiStats {
    pub home: StatInput,
    pub away: StatInput,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error("rate limited")]
    RateLimited,
    /// The provider refuses the key itself (trial over, unpaid, wrong key).
    /// Retrying won't help until the admin acts.
    #[error("refused ({status}): {message}")]
    Refused { status: u16, message: String },
    #[error("http {0}")]
    Http(String),
    #[error("unexpected response: {0}")]
    Parse(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Start times shared by five or more fixtures of one day are placeholders
/// (the provider files every unscheduled match at the opening session).
pub fn placeholder_times(fixtures: &[ApiFixture]) -> HashSet<i64> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for f in fixtures {
        if let Some(t) = f.start_at {
            *counts.entry(t).or_default() += 1;
        }
    }
    counts
        .into_iter()
        .filter(|(_, n)| *n >= 5)
        .map(|(t, _)| t)
        .collect()
}

// ---------------------------------------------------------------------------
// Linking players by name
// ---------------------------------------------------------------------------

pub fn normalize(name: &str) -> String {
    let lower = name.to_lowercase().replace(['’', '`'], "'");
    lower
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' | 'ě' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
            'ú' | 'ù' | 'û' | 'ü' | 'ů' => 'u',
            'ý' | 'ÿ' => 'y',
            'č' | 'ç' | 'ć' => 'c',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            'ř' => 'r',
            'ň' | 'ñ' | 'ń' => 'n',
            'ł' => 'l',
            'đ' => 'd',
            c => c,
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Find our player for a provider player: exact (normalised) name first,
/// then the slug (`surname-firstname`) by surname plus the first three
/// letters of the first name. Only an unambiguous match counts.
pub fn match_player(api: &ApiPlayer, ours: &[(i64, String)]) -> Option<i64> {
    let target = normalize(&api.name);
    if let Some((id, _)) = ours.iter().find(|(_, n)| normalize(n) == target) {
        return Some(*id);
    }
    let parts: Vec<&str> = api.slug.split('-').filter(|p| !p.is_empty()).collect();
    let (surname, first) = (parts.first()?, parts.get(1).copied().unwrap_or(""));
    let candidates: Vec<i64> = ours
        .iter()
        .filter(|(_, n)| {
            let words: Vec<String> = normalize(n)
                .replace('-', " ")
                .split(' ')
                .map(str::to_owned)
                .collect();
            words.iter().any(|w| w == surname)
                && (first.is_empty() || normalize(n).contains(&first[..first.len().min(3)]))
        })
        .map(|(id, _)| *id)
        .collect();
    match candidates.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Decisions per match
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct OurMatch {
    pub id: i64,
    pub player1_id: i64,
    pub player2_id: i64,
    pub best_of: i64,
    pub start_at: Option<i64>,
    pub status: String,
    pub sets1: Option<i64>,
    pub sets2: Option<i64>,
    pub result_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Nothing,
    SetStart(i64),
    /// Save a result, sets from our player 1's perspective.
    SaveResult {
        sets1: i64,
        sets2: i64,
    },
    /// Something to tell the admin once (key, Dutch message).
    Warn(String, String),
}

/// What to do with our match given the provider's fixture. `home_is_p1`
/// tells whether the provider's home player is our player 1.
pub fn decide(
    ours: &OurMatch,
    api: &ApiFixture,
    home_is_p1: bool,
    placeholder: bool,
    ts: i64,
) -> Action {
    match api.status.as_str() {
        "finished" => {
            let (Some(h), Some(a)) = (api.home_score, api.away_score) else {
                return Action::Warn(
                    format!("noscore:{}", api.id),
                    format!(
                        "{} – {}: afgelopen, maar nog zonder uitslag bij de bron.",
                        api.home.name, api.away.name
                    ),
                );
            };
            let (sets1, sets2) = if home_is_p1 { (h, a) } else { (a, h) };
            if results::validate_score(ours.best_of, sets1, sets2).is_err() {
                return Action::Warn(
                    format!("badscore:{}:{sets1}-{sets2}", api.id),
                    format!(
                        "{} – {}: de bron meldt {h}-{a}, dat past niet bij best of {}. Voer deze uitslag zelf in.",
                        api.home.name, api.away.name, ours.best_of
                    ),
                );
            }
            let same =
                ours.status == "finished" && ours.sets1 == Some(sets1) && ours.sets2 == Some(sets2);
            if same {
                return Action::Nothing;
            }
            if ours.status == "finished" && ours.result_source.as_deref() != Some("sync") {
                return Action::Warn(
                    format!("conflict:{}:{sets1}-{sets2}", api.id),
                    format!(
                        "{} – {}: jouw uitslag {}-{} wijkt af van de bron ({sets1}-{sets2}). Jouw uitslag blijft staan.",
                        api.home.name,
                        api.away.name,
                        ours.sets1.unwrap_or(0),
                        ours.sets2.unwrap_or(0)
                    ),
                );
            }
            Action::SaveResult { sets1, sets2 }
        }
        "inprogress" | "interrupted" | "suspended" => {
            // Lock predictions now, also when the start time was unknown.
            match ours.start_at {
                Some(start) if start <= ts => Action::Nothing,
                _ if ours.status == "finished" => Action::Nothing,
                _ => Action::SetStart(ts),
            }
        }
        "notstarted" => match api.start_at {
            // A session start only fills in a missing time.
            Some(_) if api.start_is_session && ours.start_at.is_some() => Action::Nothing,
            Some(start) if !placeholder && ours.status != "finished" => {
                let differs = ours.start_at.is_none_or(|s| (s - start).abs() >= 60);
                if differs {
                    Action::SetStart(start)
                } else {
                    Action::Nothing
                }
            }
            _ => Action::Nothing,
        },
        _ => Action::Nothing,
    }
}

/// The UTC dates of these start times, oldest first, each once.
/// The UTC dates from `first` to `last` (inclusive), at most `max` of them.
pub fn days_between(first: i64, last: i64, max: usize) -> Vec<String> {
    let midnight = |t: i64| t - t.rem_euclid(86_400);
    let starts: Vec<i64> = (midnight(first)..=midnight(last))
        .step_by(86_400)
        .take(max)
        .collect();
    overdue_days(&starts)
}

pub fn overdue_days(starts: &[i64]) -> Vec<String> {
    let mut days: Vec<String> = starts
        .iter()
        .filter_map(|t| OffsetDateTime::from_unix_timestamp(*t).ok())
        .map(|d| format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()))
        .collect();
    days.sort();
    days.dedup();
    days
}

/// Which UTC days to fetch at `ts`, given when "ahead" days were last
/// fetched and whether the tournament is under way. Today: every run during
/// the playing window (10:00–24:00 UTC); yesterday: after midnight until
/// 03:00 for late finishes; tomorrow and the day after: every four hours,
/// for the order of play.
pub fn days_to_fetch(
    ts: i64,
    last_ahead: Option<i64>,
    under_way: bool,
    force: bool,
) -> Vec<(String, bool)> {
    let Ok(dt) = OffsetDateTime::from_unix_timestamp(ts) else {
        return Vec::new();
    };
    let day = |offset: i64| {
        let d = dt + time::Duration::days(offset);
        format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
    };
    let mut days = Vec::new();
    let hour = dt.hour();
    if under_way && (force || hour >= 10) {
        days.push((day(0), false));
    }
    if under_way && hour < 3 {
        days.push((day(-1), false));
    }
    if force || last_ahead.is_none_or(|t| ts - t >= 4 * 3600) {
        days.push((day(1), true));
        days.push((day(2), true));
    }
    days
}

// ---------------------------------------------------------------------------
// Source: the provider behind a trait
// ---------------------------------------------------------------------------

pub trait Source: Sync {
    fn fixtures(
        &self,
        day: &str,
    ) -> impl Future<Output = Result<Vec<ApiFixture>, SyncError>> + Send;
    /// Per-match stats; `None` when the provider has none (the stats an
    /// admin entered then stay as they are).
    fn statistics(
        &self,
        fixture_id: i64,
    ) -> impl Future<Output = Result<Option<ApiStats>, SyncError>> + Send;
    /// Calls left today, if the provider said so.
    fn remaining(&self) -> Option<i64>;
    /// The quota those calls come out of, if the provider said so.
    fn limit(&self) -> Option<i64> {
        None
    }
}

/// The provider's own explanation from an error body
/// (`{"error": {"code": …, "message": …}}`), else the start of the body.
pub fn provider_message(body: &str) -> String {
    #[derive(Deserialize)]
    struct Body {
        error: Inner,
    }
    #[derive(Deserialize)]
    struct Inner {
        #[serde(default)]
        code: Option<String>,
        #[serde(default)]
        message: Option<String>,
    }
    match serde_json::from_str::<Body>(body) {
        Ok(Body {
            error: Inner { code, message },
        }) => {
            let text = message.or(code).unwrap_or_default();
            text.chars().take(300).collect()
        }
        Err(_) => body.chars().take(200).collect(),
    }
}

/// Log a failed run for the admin and return the Dutch message. A refused
/// key also stops the automatic runs until a manual run succeeds.
pub async fn record_failure(
    db: &SqlitePool,
    err: &SyncError,
    ts: i64,
) -> Result<String, sqlx::Error> {
    let message = match err {
        SyncError::Refused { status, message } => {
            state_set(db, "stopped", &ts.to_string()).await?;
            refused_message(*status, message)
        }
        other => format!("Synchroniseren mislukt: {other}"),
    };
    log(db, "error", &message).await?;
    Ok(message)
}

/// What the admin reads when the provider refuses the key (Dutch).
pub fn refused_message(status: u16, message: &str) -> String {
    let what = match status {
        402 => "De bron wil betaling: het abonnement is afgelopen of niet betaald.",
        401 => "De bron kent de sleutel niet (meer). Controleer thesportsdb_key.",
        _ => "De bron weigert de sleutel. Controleer thesportsdb_key.",
    };
    format!(
        "{what} De automatische uitslagen staan stil; voer de uitslagen zelf in onder Uitslagen. \
         Is het opgelost (ander abonnement of nieuwe sleutel), klik dan op Nu bijwerken. \
         Melding van de bron: {message}"
    )
}

// ---------------------------------------------------------------------------
// Running a sync
// ---------------------------------------------------------------------------

pub async fn state_get(db: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!("SELECT value FROM sync_state WHERE key = ?", key)
        .fetch_optional(db)
        .await
}

pub async fn state_set(db: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO sync_state (key, value) VALUES (?, ?)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        key,
        value
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn state_delete(db: &SqlitePool, key: &str) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM sync_state WHERE key = ?", key)
        .execute(db)
        .await?;
    Ok(())
}

/// Add a message to the admin's sync log. The same message as the newest
/// one only moves that one's time, so a repeating failure is one line.
pub async fn log(db: &SqlitePool, level: &str, message: &str) -> Result<(), sqlx::Error> {
    let ts = now();
    let repeated = sqlx::query!(
        "UPDATE sync_log SET created_at = ?
         WHERE id = (SELECT MAX(id) FROM sync_log) AND level = ? AND message = ?",
        ts,
        level,
        message
    )
    .execute(db)
    .await?;
    if repeated.rows_affected() > 0 {
        return Ok(());
    }
    sqlx::query!(
        "INSERT INTO sync_log (created_at, level, message) VALUES (?, ?, ?)",
        ts,
        level,
        message
    )
    .execute(db)
    .await?;
    // Keep the log small.
    sqlx::query!(
        "DELETE FROM sync_log WHERE id NOT IN (SELECT id FROM sync_log ORDER BY id DESC LIMIT 500)"
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Log a warning only the first time this key is seen.
async fn warn_once(db: &SqlitePool, key: &str, message: &str) -> Result<(), sqlx::Error> {
    let state_key = format!("warned:{key}");
    if state_get(db, &state_key).await?.is_none() {
        log(db, "warn", message).await?;
        state_set(db, &state_key, "1").await?;
    }
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Summary {
    pub days: Vec<String>,
    pub fixtures: usize,
    pub linked_players: usize,
    pub start_times: usize,
    pub results: usize,
    pub warnings: usize,
}

/// One sync run. `force` fetches today and the coming days regardless of
/// the hour (the admin's "Nu bijwerken").
pub async fn run_once<S: Source>(
    db: &SqlitePool,
    source: &S,
    ts: i64,
    force: bool,
) -> Result<Summary, SyncError> {
    let summary = Summary::default();
    let Some(t) = tournament::current(db).await? else {
        return Ok(summary);
    };
    let unfinished = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM matches WHERE tournament_id = ? AND status != 'finished'",
        t.id
    )
    .fetch_one(db)
    .await?;
    if unfinished == 0 {
        return Ok(summary);
    }
    // Refused by the provider: wait for the admin's "Nu bijwerken".
    if !force && state_get(db, "stopped").await?.is_some() {
        return Ok(summary);
    }
    if let Some(paused) = state_get(db, "paused_until")
        .await?
        .and_then(|v| v.parse::<i64>().ok())
        && paused > ts
        && !force
    {
        return Ok(summary);
    }

    let under_way = ts >= t.start_at - 12 * 3600;
    let last_ahead = state_get(db, "last_ahead")
        .await?
        .and_then(|v| v.parse::<i64>().ok());
    let mut days = days_to_fetch(ts, last_ahead, under_way, force);
    // Results are sometimes typed in the next morning: fetch again the days
    // of matches that started (up to three days ago) without a result yet.
    let from = ts - 3 * 24 * 3600;
    let overdue: Vec<i64> = sqlx::query_scalar!(
        r#"SELECT start_at AS "start_at!" FROM matches
           WHERE tournament_id = ? AND status != 'finished'
             AND start_at IS NOT NULL AND start_at BETWEEN ? AND ?"#,
        t.id,
        from,
        ts
    )
    .fetch_all(db)
    .await?;
    for day in overdue_days(&overdue) {
        if !days.iter().any(|(d, _)| *d == day) {
            days.push((day, false));
        }
    }
    // With the order-of-play days (every four hours, or "Nu bijwerken"):
    // also the days of drawn matches that are not linked yet, so the whole
    // draw links before the tournament instead of two days at a time.
    if days.iter().any(|(_, ahead)| *ahead) {
        let unlinked = sqlx::query!(
            r#"SELECT COUNT(*) AS "count!: i64", MAX(start_at) AS "last: i64" FROM matches
               WHERE tournament_id = ? AND status != 'finished' AND external_id IS NULL
                 AND player1_id IS NOT NULL AND player2_id IS NOT NULL"#,
            t.id
        )
        .fetch_one(db)
        .await?;
        if unlinked.count > 0 {
            // Matches without a start time can be on any day, so take every
            // day from the start of the tournament (or three days ago),
            // except days that already have a linked match.
            let linked: Vec<i64> = sqlx::query_scalar!(
                r#"SELECT start_at AS "start_at!" FROM matches
                   WHERE tournament_id = ? AND external_id IS NOT NULL
                     AND start_at IS NOT NULL"#,
                t.id
            )
            .fetch_all(db)
            .await?;
            let done = overdue_days(&linked);
            let first = t.start_at.max(from);
            let last = unlinked.last.unwrap_or(first).max(first);
            for day in days_between(first, last, MAX_UNLINKED_DAYS) {
                if !done.contains(&day) && !days.iter().any(|(d, _)| *d == day) {
                    days.push((day, true));
                }
            }
        }
    }
    if days.is_empty() {
        return Ok(summary);
    }
    // The free key allows about ten calls a minute; the rest follows on a
    // later run.
    days.truncate(MAX_DAYS_PER_RUN);
    sync_days(db, source, ts, &t, &days).await
}

/// At most this many days are fetched in one run.
const MAX_DAYS_PER_RUN: usize = 8;

/// At most this many extra days for unlinked matches per run (the first
/// round spans about nine days, with Christmas in between).
const MAX_UNLINKED_DAYS: usize = 14;

/// Sync the given days (date, counts-as-ahead). `run_once` picks the days;
/// `dartpijl sync --date` passes one explicitly.
pub async fn sync_days<S: Source>(
    db: &SqlitePool,
    source: &S,
    ts: i64,
    t: &tournament::Tournament,
    days: &[(String, bool)],
) -> Result<Summary, SyncError> {
    let mut summary = Summary::default();
    let mut players: Vec<(i64, String, Option<i64>)> = sqlx::query!(
        r#"SELECT id AS "id!", name, external_id FROM players WHERE tournament_id = ?"#,
        t.id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.id, r.name, r.external_id))
    .collect();

    let mut changed = false;
    let mut fetched_ahead = false;
    for (day, ahead) in days {
        if source.remaining().is_some_and(|r| r < MIN_REMAINING) {
            pause(db, ts).await?;
            break;
        }
        let fixtures = match source.fixtures(day).await {
            Ok(f) => f,
            Err(SyncError::RateLimited) => {
                pause(db, ts).await?;
                log(
                    db,
                    "warn",
                    "Limiet van de bron bereikt; de sync pauzeert even.",
                )
                .await?;
                break;
            }
            Err(e) => return Err(e),
        };
        summary.days.push(day.clone());
        summary.fixtures += fixtures.len();
        let placeholders = placeholder_times(&fixtures);

        for f in &fixtures {
            // Link both players (persisting the provider id once matched).
            let mut ids = [None, None];
            for (slot, api) in [(0, &f.home), (1, &f.away)] {
                if let Some((id, _, _)) = players.iter().find(|(_, _, ext)| *ext == Some(api.id)) {
                    ids[slot] = Some(*id);
                    continue;
                }
                let unlinked: Vec<(i64, String)> = players
                    .iter()
                    .filter(|(_, _, ext)| ext.is_none())
                    .map(|(id, n, _)| (*id, n.clone()))
                    .collect();
                match match_player(api, &unlinked) {
                    Some(id) => {
                        sqlx::query!(
                            "UPDATE players SET external_id = ? WHERE id = ?",
                            api.id,
                            id
                        )
                        .execute(db)
                        .await?;
                        if let Some(p) = players.iter_mut().find(|(pid, _, _)| *pid == id) {
                            p.2 = Some(api.id);
                        }
                        summary.linked_players += 1;
                        ids[slot] = Some(id);
                    }
                    None => {
                        warn_once(
                            db,
                            &format!("player:{}", api.id),
                            &format!("Speler {} uit de bron staat niet in de loting (of is niet eenduidig).", api.name),
                        )
                        .await?;
                        summary.warnings += 1;
                    }
                }
            }
            let [Some(home), Some(away)] = ids else {
                continue;
            };

            // Our match with exactly these two players.
            let Some(m) = sqlx::query_as!(
                OurMatch,
                r#"SELECT id AS "id!", player1_id AS "player1_id!", player2_id AS "player2_id!",
                          best_of, start_at, status, sets1, sets2, result_source
                   FROM matches
                   WHERE tournament_id = ?
                     AND ((player1_id = ? AND player2_id = ?) OR (player1_id = ? AND player2_id = ?))"#,
                t.id,
                home,
                away,
                away,
                home
            )
            .fetch_optional(db)
            .await?
            else {
                // A later round our tree hasn't reached yet, or a different pairing.
                if f.status == "finished" {
                    warn_once(
                        db,
                        &format!("nomatch:{}", f.id),
                        &format!("{} – {}: geen partij met deze twee spelers in het schema.", f.home.name, f.away.name),
                    )
                    .await?;
                    summary.warnings += 1;
                }
                continue;
            };
            sqlx::query!(
                "UPDATE matches SET external_id = ? WHERE id = ? AND external_id IS NULL",
                f.id,
                m.id
            )
            .execute(db)
            .await?;

            // Session starts are shared on purpose; only real per-match times
            // can be a provider's placeholder.
            let placeholder =
                !f.start_is_session && f.start_at.is_some_and(|s| placeholders.contains(&s));
            match decide(&m, f, m.player1_id == home, placeholder, ts) {
                Action::Nothing => {}
                Action::SetStart(start) => {
                    match results::set_start(db, t.id, None, m.id, Some(start)).await {
                        Ok(()) => summary.start_times += 1,
                        Err(ResultError::Database(e)) => return Err(e.into()),
                        Err(ResultError::Invalid(_)) => {}
                    }
                }
                Action::Warn(key, message) => {
                    warn_once(db, &key, &message).await?;
                    summary.warnings += 1;
                }
                Action::SaveResult { sets1, sets2 } => {
                    let stats = match source.statistics(f.id).await {
                        Ok(Some(s)) => Some(s),
                        Ok(None) => None,
                        Err(SyncError::RateLimited) => {
                            pause(db, ts).await?;
                            break;
                        }
                        // Without stats now: try again next run.
                        Err(e) => {
                            tracing::warn!(error = %e, fixture = f.id, "statistics not available yet");
                            continue;
                        }
                    };
                    // What is stored now: kept when the provider has no
                    // stats, and a ticked nine-darter is always kept.
                    let existing: Vec<(i64, StatInput)> = sqlx::query!(
                        "SELECT player_id, count_180, highest_finish, average, nine_darter
                         FROM match_stats WHERE match_id = ?",
                        m.id
                    )
                    .fetch_all(db)
                    .await?
                    .into_iter()
                    .map(|r| {
                        (
                            r.player_id,
                            StatInput {
                                count_180: r.count_180,
                                highest_finish: r.highest_finish,
                                average: r.average,
                                nine_darter: r.nine_darter,
                            },
                        )
                    })
                    .collect();
                    let stored = |p: i64| {
                        existing
                            .iter()
                            .find(|(id, _)| *id == p)
                            .map(|(_, s)| s.clone())
                            .unwrap_or_default()
                    };
                    let (stats1, stats2) = match stats {
                        Some(s) if m.player1_id == home => (sanitize(s.home), sanitize(s.away)),
                        Some(s) => (sanitize(s.away), sanitize(s.home)),
                        None => (stored(m.player1_id), stored(m.player2_id)),
                    };
                    let input = ResultInput {
                        sets1,
                        sets2,
                        stats1: StatInput {
                            nine_darter: stored(m.player1_id).nine_darter,
                            ..stats1
                        },
                        stats2: StatInput {
                            nine_darter: stored(m.player2_id).nine_darter,
                            ..stats2
                        },
                    };
                    match results::save(db, t.id, ResultSource::Sync, m.id, &input).await {
                        Ok(()) => {
                            summary.results += 1;
                            changed = true;
                            let winner = if sets1 > sets2 {
                                m.player1_id
                            } else {
                                m.player2_id
                            };
                            let winner = name_of(&players, winner);
                            log(
                                db,
                                "info",
                                &format!(
                                    "Uitslag {} – {}: {sets1}-{sets2} ({winner} wint).",
                                    name_of(&players, m.player1_id),
                                    name_of(&players, m.player2_id)
                                ),
                            )
                            .await?;
                        }
                        Err(ResultError::Invalid(message)) => {
                            warn_once(
                                db,
                                &format!("save:{}", f.id),
                                &format!("{} – {}: {message}", f.home.name, f.away.name),
                            )
                            .await?;
                            summary.warnings += 1;
                        }
                        Err(ResultError::Database(e)) => return Err(e.into()),
                    }
                }
            }
        }
        fetched_ahead |= *ahead;
    }

    if fetched_ahead {
        state_set(db, "last_ahead", &ts.to_string()).await?;
    }
    if changed {
        standings::refresh(db, t.id).await?;
    }
    state_set(db, "last_run", &ts.to_string()).await?;
    if let Some(left) = source.remaining() {
        state_set(db, "remaining", &left.to_string()).await?;
    }
    if let Some(limit) = source.limit() {
        state_set(db, "limit", &limit.to_string()).await?;
    }
    state_delete(db, "stopped").await?;
    Ok(summary)
}

fn name_of(players: &[(i64, String, Option<i64>)], id: i64) -> String {
    players
        .iter()
        .find(|(pid, _, _)| *pid == id)
        .map_or_else(|| "?".to_owned(), |(_, n, _)| n.clone())
}

/// Drop provider values our validation would refuse instead of losing the
/// whole result over one odd number.
fn sanitize(stats: StatInput) -> StatInput {
    StatInput {
        count_180: stats.count_180.clamp(0, 200),
        highest_finish: stats
            .highest_finish
            .filter(|f| (2..=170).contains(f) && !crate::bonus::IMPOSSIBLE_FINISHES.contains(f)),
        average: stats
            .average
            .filter(|a| a.is_finite() && (0.0..=180.0).contains(a)),
        nine_darter: stats.nine_darter,
    }
}

async fn pause(db: &SqlitePool, ts: i64) -> Result<(), sqlx::Error> {
    state_set(db, "paused_until", &(ts + 30 * 60).to_string()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_message_reads_the_error_body() {
        let body = r#"{"error":{"upgradeUrl":"https://example.test/pricing","code":"free_trial_ended","message":"Your free trial ended."}}"#;
        assert_eq!(provider_message(body), "Your free trial ended.");
        let code_only = r#"{"error":{"code":"invalid_key"}}"#;
        assert_eq!(provider_message(code_only), "invalid_key");
        assert_eq!(provider_message("Bad Gateway"), "Bad Gateway");
    }

    #[test]
    fn refused_message_is_dutch_and_keeps_the_reason() {
        let m = refused_message(402, "Your free trial ended.");
        assert!(m.starts_with("De bron wil betaling"), "{m}");
        assert!(m.ends_with("Your free trial ended."), "{m}");
        assert!(refused_message(401, "x").contains("thesportsdb_key"));
    }

    fn api(id: i64, name: &str, slug: &str) -> ApiPlayer {
        ApiPlayer {
            id,
            name: name.into(),
            slug: slug.into(),
        }
    }

    fn fixture(status: &str, home: (i64, i64), start: Option<i64>) -> ApiFixture {
        ApiFixture {
            id: 99,
            status: status.into(),
            start_at: start,
            start_is_session: false,
            round: "Round of 128".into(),
            home: api(1, "Luke Littler", "littler-luke"),
            away: api(2, "Christian Kist", "kist-christian"),
            home_score: (status == "finished").then_some(home.0),
            away_score: (status == "finished").then_some(home.1),
        }
    }

    fn ours() -> OurMatch {
        OurMatch {
            id: 7,
            player1_id: 10,
            player2_id: 20,
            best_of: 5,
            start_at: Some(1000),
            status: "scheduled".into(),
            sets1: None,
            sets2: None,
            result_source: None,
        }
    }

    #[test]
    fn a_session_start_only_fills_a_missing_time() {
        let session = ApiFixture {
            start_is_session: true,
            ..fixture("notstarted", (0, 0), Some(5000))
        };
        assert_eq!(decide(&ours(), &session, true, false, 0), Action::Nothing);
        let unknown = OurMatch {
            start_at: None,
            ..ours()
        };
        assert_eq!(
            decide(&unknown, &session, true, false, 0),
            Action::SetStart(5000)
        );
    }

    #[test]
    fn days_between_covers_every_date_once() {
        // 2026-12-11 19:00 to 2026-12-14 12:30 UTC.
        let first = 1_797_102_000 - 86_400;
        assert_eq!(
            days_between(first, 1_797_078_600 + 2 * 86_400, 10),
            ["2026-12-11", "2026-12-12", "2026-12-13", "2026-12-14"]
        );
        assert_eq!(days_between(first, first, 10), ["2026-12-11"]);
        assert_eq!(days_between(first, first + 20 * 86_400, 3).len(), 3);
    }

    #[test]
    fn overdue_days_are_utc_dates_once() {
        // 2026-12-11 19:00, 21:00 and 2026-12-12 12:30 UTC.
        assert_eq!(
            overdue_days(&[
                1_797_102_000 - 86_400 + 7200,
                1_797_102_000 - 86_400,
                1_797_078_600
            ]),
            ["2026-12-11", "2026-12-12"]
        );
    }

    #[test]
    fn placeholder_times_are_crowded() {
        let mut list: Vec<ApiFixture> = (0..6)
            .map(|_| fixture("notstarted", (0, 0), Some(500)))
            .collect();
        list.push(fixture("notstarted", (0, 0), Some(800)));
        assert_eq!(placeholder_times(&list), HashSet::from([500]));
    }

    #[test]
    fn players_match_by_name_or_slug() {
        let ours = vec![
            (1, "Luke Littler".to_owned()),
            (2, "Christian Kist".to_owned()),
            (3, "András Borbély".to_owned()),
            (4, "Rob Owen".to_owned()),
            (5, "Ryan Owen".to_owned()),
        ];
        assert_eq!(match_player(&api(9, "luke  littler", ""), &ours), Some(1));
        assert_eq!(
            match_player(&api(9, "Kist C.", "kist-christian"), &ours),
            Some(2)
        );
        assert_eq!(
            match_player(&api(9, "Borbély András", "borbely-andras"), &ours),
            Some(3)
        );
        assert_eq!(
            match_player(&api(9, "Robert Owen", "owen-robert"), &ours),
            Some(4)
        );
        // Ambiguous: two Owens with an "r" first name and no clear prefix.
        assert_eq!(match_player(&api(9, "R. Owen", "owen-r"), &ours), None);
        assert_eq!(
            match_player(&api(9, "Nobody", "nobody-at-all"), &ours),
            None
        );
    }

    #[test]
    fn finished_saves_from_our_perspective() {
        let f = fixture("finished", (1, 3), Some(1000));
        assert_eq!(
            decide(&ours(), &f, true, false, 5000),
            Action::SaveResult { sets1: 1, sets2: 3 }
        );
        assert_eq!(
            decide(&ours(), &f, false, false, 5000),
            Action::SaveResult { sets1: 3, sets2: 1 }
        );
    }

    #[test]
    fn impossible_scores_are_reported_not_saved() {
        let f = fixture("finished", (2, 1), Some(1000)); // legs, or a walkover
        assert!(
            matches!(decide(&ours(), &f, true, false, 5000), Action::Warn(_, m) if m.contains("best of 5"))
        );
    }

    #[test]
    fn admin_results_are_never_overwritten() {
        let mut m = ours();
        m.status = "finished".into();
        m.sets1 = Some(3);
        m.sets2 = Some(2);
        m.result_source = Some("admin".into());
        let f = fixture("finished", (3, 1), Some(1000));
        assert!(
            matches!(decide(&m, &f, true, false, 5000), Action::Warn(_, msg) if msg.contains("blijft staan"))
        );
        // A synced result that the source corrects is updated.
        m.result_source = Some("sync".into());
        assert_eq!(
            decide(&m, &f, true, false, 5000),
            Action::SaveResult { sets1: 3, sets2: 1 }
        );
        // Same result: nothing to do.
        m.sets2 = Some(1);
        assert_eq!(decide(&m, &f, true, false, 5000), Action::Nothing);
    }

    #[test]
    fn in_progress_locks_predictions() {
        let mut m = ours();
        m.start_at = None;
        assert_eq!(
            decide(&m, &fixture("inprogress", (0, 0), None), true, false, 5000),
            Action::SetStart(5000)
        );
        m.start_at = Some(9000); // later than now: bring forward
        assert_eq!(
            decide(&m, &fixture("inprogress", (0, 0), None), true, false, 5000),
            Action::SetStart(5000)
        );
        m.start_at = Some(4000);
        assert_eq!(
            decide(&m, &fixture("inprogress", (0, 0), None), true, false, 5000),
            Action::Nothing
        );
    }

    #[test]
    fn start_times_follow_the_order_of_play_but_not_placeholders() {
        let m = ours();
        assert_eq!(
            decide(
                &m,
                &fixture("notstarted", (0, 0), Some(4600)),
                true,
                false,
                0
            ),
            Action::SetStart(4600)
        );
        assert_eq!(
            decide(
                &m,
                &fixture("notstarted", (0, 0), Some(4600)),
                true,
                true,
                0
            ),
            Action::Nothing
        );
        assert_eq!(
            decide(
                &m,
                &fixture("notstarted", (0, 0), Some(1030)),
                true,
                false,
                0
            ),
            Action::Nothing
        );
    }

    #[test]
    fn days_depend_on_the_hour() {
        // 2026-12-11 20:00 UTC, ahead fetched an hour ago.
        let evening = 1_797_019_200;
        let dates = |v: Vec<(String, bool)>| v.into_iter().map(|(d, _)| d).collect::<Vec<_>>();
        assert_eq!(
            dates(days_to_fetch(evening, Some(evening - 3600), true, false)),
            vec!["2026-12-11"]
        );
        // Ahead days every four hours.
        assert_eq!(
            days_to_fetch(evening, Some(evening - 5 * 3600), true, false),
            vec![
                ("2026-12-11".to_owned(), false),
                ("2026-12-12".to_owned(), true),
                ("2026-12-13".to_owned(), true)
            ]
        );
        // 01:00 UTC: yesterday for late finishes, not today yet.
        let night = 1_797_037_200;
        assert_eq!(
            dates(days_to_fetch(night, Some(night), true, false)),
            vec!["2026-12-11"]
        );
        // Before the tournament only the coming days.
        assert_eq!(
            dates(days_to_fetch(evening, None, false, false)),
            vec!["2026-12-12", "2026-12-13"]
        );
        // The admin's button fetches everything relevant at once.
        assert_eq!(
            dates(days_to_fetch(night, Some(night), true, true)),
            vec!["2026-12-12", "2026-12-11", "2026-12-13", "2026-12-14"]
        );
    }
}
