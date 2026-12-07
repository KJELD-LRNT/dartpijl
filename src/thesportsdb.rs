//! Results and the order of play from TheSportsDB (free key `123`).
//!
//! TheSportsDB files darts as one event per tournament day in the "PDC
//! Darts" league (4554). The matches of that day are free text in
//! `strResult`, typed by volunteers, one per line:
//!
//! ```text
//! Afternoon Session (1230 GMT)
//! Round One x4
//! 1 Scott Williams v Jeffrey de Zwaan              (still to play)
//! Niels Zonneveld 3-0 Haupai Puha (3-2, 3-2, 3-0)  (result, then sets)
//! ```
//!
//! [`parse_day_text`] turns that into [`ApiFixture`]s for the normal sync.
//! It is lenient about the typing (a leading order number, a stray `v`, a
//! result written as `A v B (3-0, 3-1, 3-2)`) and leaves out everything it
//! can't read; the sync itself still only saves a score that fits the match.
//! There are no per-match statistics (180's, checkouts, averages), so
//! [`Source::statistics`] answers `None` and the admin enters them.

use std::sync::atomic::{AtomicI64, Ordering};

use serde::Deserialize;
use time::{Date, Month, PrimitiveDateTime, Time};

use crate::sync::{ApiFixture, ApiPlayer, ApiStats, Source, SyncError, normalize};

/// Events whose name contains this are the World Championship.
const EVENT_NAME: &str = "world darts championship";

#[derive(Deserialize)]
struct RawDay {
    #[serde(default)]
    events: Option<Vec<RawEvent>>,
}

#[derive(Deserialize)]
struct RawEvent {
    #[serde(rename = "strEvent", default)]
    name: Option<String>,
    #[serde(rename = "dateEvent", default)]
    date: Option<String>,
    #[serde(rename = "strResult", default)]
    text: Option<String>,
}

/// Parse an `eventsday.php` response: the World Championship matches of
/// that day. An empty day is `{"events": null}`.
pub fn parse_day(body: &str) -> Result<Vec<ApiFixture>, SyncError> {
    let day: RawDay = serde_json::from_str(body).map_err(|e| SyncError::Parse(e.to_string()))?;
    Ok(day
        .events
        .unwrap_or_default()
        .into_iter()
        .filter(|e| {
            e.name
                .as_deref()
                .is_some_and(|n| n.to_lowercase().contains(EVENT_NAME))
        })
        .flat_map(|e| match (e.date, e.text) {
            (Some(date), Some(text)) => parse_day_text(&date, &text),
            _ => Vec::new(),
        })
        .collect())
}

/// The matches in one day's text (`date` as `YYYY-MM-DD`).
pub fn parse_day_text(date: &str, text: &str) -> Vec<ApiFixture> {
    let day = parse_date(date);
    let mut session_start = None;
    let mut fixtures = Vec::new();
    for line in text.lines() {
        if let Some(time) = session_time(line) {
            session_start = day.map(|d| {
                PrimitiveDateTime::new(d, time)
                    .assume_utc()
                    .unix_timestamp()
            });
            continue;
        }
        let Some(m) = parse_line(line) else {
            continue;
        };
        let home = player(&m.home);
        let away = player(&m.away);
        let (status, home_score, away_score) = match m.score {
            Some((h, a)) => ("finished", Some(h), Some(a)),
            None => ("notstarted", None, None),
        };
        fixtures.push(ApiFixture {
            id: fixture_id(date, &home.name, &away.name),
            status: status.to_owned(),
            start_at: session_start,
            start_is_session: true,
            round: String::new(),
            home,
            away,
            home_score,
            away_score,
        });
    }
    fixtures
}

#[derive(Debug, PartialEq)]
struct Line {
    home: String,
    away: String,
    /// Sets, when the match is played.
    score: Option<(i64, i64)>,
}

/// One match line, or `None` for headers, byes and anything unreadable.
fn parse_line(line: &str) -> Option<Line> {
    let line = line.trim();
    // The set scores in brackets (the closing one is sometimes missing).
    let (main, sets) = match line.split_once('(') {
        Some((main, rest)) => (main.trim(), Some(rest.trim_end_matches(')'))),
        None => (line, None),
    };
    let mut words: Vec<&str> = main.split_whitespace().collect();
    // A leading order-of-play number: "3 Luke Littler v Christian Kist".
    if words
        .first()
        .is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()))
    {
        words.remove(0);
    }
    let name = |w: &[&str]| -> Option<String> {
        // A stray "v" next to a name ("Peter Wright v").
        let w: Vec<&str> = w.iter().copied().filter(|x| *x != "v").collect();
        (!w.is_empty()).then(|| w.join(" "))
    };
    if let Some(at) = words.iter().position(|w| score_token(w).is_some()) {
        let score = score_token(words[at])?;
        return Some(Line {
            home: name(&words[..at])?,
            away: name(&words[at + 1..])?,
            score: Some(score),
        });
    }
    let at = words.iter().position(|w| *w == "v")?;
    let (home, away) = (name(&words[..at])?, name(&words[at + 1..])?);
    // "A v B (3-0, 3-1, 3-2)": played, the score itself left out.
    let score = sets.and_then(sets_won);
    Some(Line { home, away, score })
}

/// `3-1` as (3, 1).
fn score_token(word: &str) -> Option<(i64, i64)> {
    let (a, b) = word.split_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit());
    if !digits(a) || !digits(b) {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// Sets won by each player from the leg scores per set ("3-2, 1-3, 3-0").
fn sets_won(sets: &str) -> Option<(i64, i64)> {
    let mut won = (0, 0);
    for set in sets.split(',') {
        let (a, b) = score_token(set.trim())?;
        match a.cmp(&b) {
            std::cmp::Ordering::Greater => won.0 += 1,
            std::cmp::Ordering::Less => won.1 += 1,
            std::cmp::Ordering::Equal => return None,
        }
    }
    (won != (0, 0)).then_some(won)
}

/// `Evening Session (1900 GMT)` → 19:00 (GMT is UTC in December).
fn session_time(line: &str) -> Option<Time> {
    let (before, _) = line.split_once(" GMT)")?;
    let hhmm = before.rsplit('(').next()?.trim();
    if hhmm.len() != 4 || !hhmm.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (h, m) = (hhmm[..2].parse().ok()?, hhmm[2..].parse().ok()?);
    Time::from_hms(h, m, 0).ok()
}

fn parse_date(date: &str) -> Option<Date> {
    let mut parts = date.splitn(3, '-').map(|p| p.parse::<i32>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    Date::from_calendar_date(
        y,
        Month::try_from(u8::try_from(m).ok()?).ok()?,
        u8::try_from(d).ok()?,
    )
    .ok()
}

/// Players have no id at TheSportsDB; a stable one from the name.
fn player(name: &str) -> ApiPlayer {
    ApiPlayer {
        id: stable_id(&normalize(name)),
        name: name.to_owned(),
        slug: String::new(),
    }
}

/// The same pairing on the same day keeps its id across runs.
fn fixture_id(date: &str, home: &str, away: &str) -> i64 {
    let mut names = [normalize(home), normalize(away)];
    names.sort();
    stable_id(&format!("{date}|{}|{}", names[0], names[1]))
}

/// FNV-1a, kept positive and within what SQLite and JSON hold exactly.
fn stable_id(text: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash & 0x001f_ffff_ffff_ffff) as i64
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

pub struct TheSportsDb {
    client: reqwest::Client,
    base: String,
    key: String,
    league: i64,
    remaining: AtomicI64,
}

impl TheSportsDb {
    pub fn new(base: &str, key: &str, league: i64) -> Result<Self, SyncError> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("dartpijl/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| SyncError::Http(e.to_string()))?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_owned(),
            key: key.to_owned(),
            league,
            remaining: AtomicI64::new(-1),
        })
    }

    async fn get(&self, path: &str) -> Result<String, SyncError> {
        // The v1 API takes the key in the path: keep it out of error texts.
        let response = self
            .client
            .get(format!("{}/{}{path}", self.base, self.key))
            .send()
            .await
            .map_err(|e| SyncError::Http(e.without_url().to_string()))?;
        if let Some(left) = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<i64>().ok())
        {
            self.remaining.store(left, Ordering::Relaxed);
        }
        let status = response.status();
        if status.as_u16() == 429 {
            return Err(SyncError::RateLimited);
        }
        let body = response
            .text()
            .await
            .map_err(|e| SyncError::Http(e.without_url().to_string()))?;
        if (401..=403).contains(&status.as_u16()) {
            return Err(SyncError::Refused {
                status: status.as_u16(),
                message: crate::sync::provider_message(&body),
            });
        }
        if !status.is_success() {
            let snippet: String = body.chars().take(200).collect();
            return Err(SyncError::Http(format!("{status}: {snippet}")));
        }
        Ok(body)
    }
}

impl Source for TheSportsDb {
    async fn fixtures(&self, day: &str) -> Result<Vec<ApiFixture>, SyncError> {
        parse_day(
            &self
                .get(&format!("/eventsday.php?d={day}&l={}", self.league))
                .await?,
        )
    }

    async fn statistics(&self, _fixture_id: i64) -> Result<Option<ApiStats>, SyncError> {
        Ok(None)
    }

    fn remaining(&self) -> Option<i64> {
        Some(self.remaining.load(Ordering::Relaxed)).filter(|v| *v >= 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Day 2 of last year's tournament, as TheSportsDB has it.
    const PLAYED: &str = "Afternoon Session (1230 GMT)\r\nRound One x4\r\nNiels Zonneveld 3-0 Haupai Puha (3-2, 3-2, 3-0)\r\nIan White 3-2 Mervyn King (3-1, 3-0, 2-3, 2-3, 3-0)\r\n\r\n\r\nEvening Session (1900 GMT)\r\nRound One x4\r\nAndreas Harrysson 3-2 Ross Smith (2-3, 3-2, 1-3, 3-2, 3-1)";

    /// Day 2 of this year's tournament, before it is played.
    const UPCOMING: &str = "Afternoon Session (1230 GMT)\r\n1 Scott Williams v Jeffrey de Zwaan\r\n2 Cameron Menzies v Jack Drayton\r\n\r\nEvening Session (1900 GMT)\r\n5 Maik Kuivenhoven v Adam Sevada";

    fn summary(
        f: &ApiFixture,
    ) -> (
        String,
        String,
        String,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    ) {
        (
            f.home.name.clone(),
            f.away.name.clone(),
            f.status.clone(),
            f.home_score,
            f.away_score,
            f.start_at,
        )
    }

    // 2025-12-12 12:30 and 19:00 UTC.
    const AFTERNOON: i64 = 1_765_542_600;
    const EVENING: i64 = 1_765_566_000;

    #[test]
    fn results_with_their_session() {
        let f = parse_day_text("2025-12-12", PLAYED);
        let got: Vec<_> = f.iter().map(summary).collect();
        assert_eq!(
            got,
            [
                (
                    "Niels Zonneveld".into(),
                    "Haupai Puha".into(),
                    "finished".into(),
                    Some(3),
                    Some(0),
                    Some(AFTERNOON)
                ),
                (
                    "Ian White".into(),
                    "Mervyn King".into(),
                    "finished".into(),
                    Some(3),
                    Some(2),
                    Some(AFTERNOON)
                ),
                (
                    "Andreas Harrysson".into(),
                    "Ross Smith".into(),
                    "finished".into(),
                    Some(3),
                    Some(2),
                    Some(EVENING)
                ),
            ]
        );
        assert!(f.iter().all(|f| f.start_is_session));
    }

    #[test]
    fn order_of_play_without_results() {
        let f = parse_day_text("2026-12-12", UPCOMING);
        let got: Vec<_> = f
            .iter()
            .map(|f| {
                (
                    f.home.name.as_str(),
                    f.away.name.as_str(),
                    f.status.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("Scott Williams", "Jeffrey de Zwaan", "notstarted"),
                ("Cameron Menzies", "Jack Drayton", "notstarted"),
                ("Maik Kuivenhoven", "Adam Sevada", "notstarted"),
            ]
        );
        assert_eq!(f[0].start_at, Some(1_797_078_600), "2026-12-12 12:30 UTC");
        assert_eq!(f[2].start_at, Some(1_797_102_000), "2026-12-12 19:00 UTC");
    }

    #[test]
    fn without_a_session_header_there_is_no_time() {
        let f = parse_day_text(
            "2026-12-11",
            "1 Joe Cullen v Tommy Morris\r\n3 Luke Littler v Christian Kist",
        );
        assert_eq!(f.len(), 2);
        assert!(f.iter().all(|f| f.start_at.is_none()));
    }

    #[test]
    fn volunteer_typing_is_read_leniently() {
        // Score left out, but the sets are there.
        assert_eq!(
            parse_line("Luke Woodhouse v Max Hopp (3-0, 3-0, 3-1) "),
            Some(Line {
                home: "Luke Woodhouse".into(),
                away: "Max Hopp".into(),
                score: Some((3, 0))
            })
        );
        // A stray "v".
        assert_eq!(
            parse_line("Arno Merk 3-0 Peter Wright v (3-0, 3-1, 3-1)"),
            Some(Line {
                home: "Arno Merk".into(),
                away: "Peter Wright".into(),
                score: Some((3, 0))
            })
        );
        // Order number, sudden-death set, missing bracket.
        assert_eq!(
            parse_line("3 Kevin Doets 4-3 Nathan Aspinall (1-3, 3-2, 2-3, 3-2, 2-3, 3-0, 6-5"),
            Some(Line {
                home: "Kevin Doets".into(),
                away: "Nathan Aspinall".into(),
                score: Some((4, 3))
            })
        );
        // Not a match.
        for line in [
            "Jonny Clayton Bye (Dom Taylor suspended)",
            "Quarter-Finals x2",
            "Round Two x4",
            "Thursday December 11 (1900 GMT)",
            "",
        ] {
            assert_eq!(parse_line(line), None, "{line}");
        }
    }

    #[test]
    fn ids_are_stable_and_independent_of_order() {
        assert_eq!(
            fixture_id("2026-12-12", "Scott Williams", "Jeffrey de Zwaan"),
            fixture_id("2026-12-12", "jeffrey de zwaan", "Scott  Williams")
        );
        assert_ne!(
            fixture_id("2026-12-12", "Scott Williams", "Jeffrey de Zwaan"),
            fixture_id("2026-12-13", "Scott Williams", "Jeffrey de Zwaan")
        );
        assert_eq!(
            player("Sebastian Białecki").id,
            player("Sebastian Bialecki").id
        );
        assert!(stable_id("x") > 0);
    }

    #[test]
    fn only_world_championship_events() {
        let body = r#"{"events":[
            {"strEvent":"Paddy Power World Darts Championship Day 2","dateEvent":"2026-12-12","strResult":"Afternoon Session (1230 GMT)\r\n1 Scott Williams v Jeffrey de Zwaan"},
            {"strEvent":"Ladbrokes Players Championship Finals Day 3","dateEvent":"2026-12-12","strResult":"Martin Schindler 10-7 Niels Zonneveld"}
        ]}"#;
        let f = parse_day(body).expect("parses");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].home.name, "Scott Williams");
        assert!(parse_day(r#"{"events":null}"#).expect("empty").is_empty());
        assert!(parse_day("<html>").is_err());
    }
}
