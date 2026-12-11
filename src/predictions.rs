//! Match predictions: sessions, locking, validation (pure) and saving.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::results::sets_to_win;
use crate::time_util::{now, to_local};

#[derive(Debug, Clone)]
pub struct MatchInfo {
    pub id: i64,
    pub round: i64,
    pub slot: i64,
    pub player1_id: Option<i64>,
    pub player2_id: Option<i64>,
    pub player1: Option<String>,
    pub player2: Option<String>,
    pub best_of: i64,
    pub start_at: Option<i64>,
    pub sets1: Option<i64>,
    pub sets2: Option<i64>,
    pub winner_id: Option<i64>,
    pub status: String,
}

impl MatchInfo {
    /// Predictions are possible while both players are known, the match has
    /// no result and its start time has not passed. A match without a start
    /// time stays open until a result is entered.
    pub fn is_open_at(&self, ts: i64) -> bool {
        self.player1_id.is_some()
            && self.player2_id.is_some()
            && self.status == "scheduled"
            && self.winner_id.is_none()
            && self.start_at.is_none_or(|start| ts < start)
    }

    pub fn has_player(&self, player_id: i64) -> bool {
        self.player1_id == Some(player_id) || self.player2_id == Some(player_id)
    }
}

/// Possible set scores from the winner's perspective: best of 5 → 3-0, 3-1, 3-2.
pub fn possible_scores(best_of: i64) -> Vec<(i64, i64)> {
    let needed = sets_to_win(best_of);
    (0..needed).map(|l| (needed, l)).collect()
}

/// Session a match belongs to: Dutch local date plus afternoon/evening.
/// Returns a sortable key and a Dutch label like `vr 11 dec · avond`.
pub fn session_of(start_at: Option<i64>) -> (i64, String) {
    const DAYS: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
    ];
    let Some(dt) = start_at.and_then(to_local) else {
        return (i64::MAX, "Nog niet ingepland".to_owned());
    };
    let evening = dt.hour() >= 17;
    let date_key =
        i64::from(dt.year()) * 10_000 + i64::from(u8::from(dt.month())) * 100 + i64::from(dt.day());
    let label = format!(
        "{} {} {} · {}",
        DAYS[usize::from(dt.weekday().number_days_from_monday())],
        dt.day(),
        MONTHS[usize::from(u8::from(dt.month())) - 1],
        if evening { "avond" } else { "middag" }
    );
    (date_key * 10 + i64::from(evening), label)
}

/// A nudge on the home page: the next session still has open matches
/// without a prediction.
#[derive(Debug, Clone, PartialEq)]
pub struct Reminder {
    /// Session label, e.g. `vr 11 dec · avond`.
    pub session: String,
    /// When the first unpredicted match of that session locks.
    pub locks_at: i64,
    pub missing: usize,
    pub total: usize,
}

/// The reminder for the next session with open matches, if the participant
/// has not predicted all of them. Matches without a start time have no
/// deadline and are left out.
pub fn reminder(
    matches: &[MatchInfo],
    predicted: impl Fn(i64) -> bool,
    ts: i64,
) -> Option<Reminder> {
    let open: Vec<&MatchInfo> = matches
        .iter()
        .filter(|m| m.start_at.is_some() && m.is_open_at(ts))
        .collect();
    let next = open.iter().map(|m| session_of(m.start_at).0).min()?;
    let session: Vec<&&MatchInfo> = open
        .iter()
        .filter(|m| session_of(m.start_at).0 == next)
        .collect();
    let missing: Vec<i64> = session
        .iter()
        .filter(|m| !predicted(m.id))
        .filter_map(|m| m.start_at)
        .collect();
    Some(Reminder {
        session: session_of(missing.iter().copied().min()).1,
        locks_at: missing.iter().copied().min()?,
        missing: missing.len(),
        total: session.len(),
    })
}

/// "over 2 uur" or "over 25 minuten" while the lock is within a day.
pub fn time_left(ts: i64, at: i64) -> Option<String> {
    let minutes = (at - ts).div_euclid(60);
    match minutes {
        ..1 => None,
        1 => Some("over 1 minuut".to_owned()),
        2..60 => Some(format!("over {minutes} minuten")),
        60..120 => Some("over 1 uur".to_owned()),
        120..1440 => Some(format!("over {} uur", minutes / 60)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PredictionInput {
    pub match_id: i64,
    pub winner_id: i64,
    pub score: Option<(i64, i64)>,
    pub joker: bool,
}

/// Raw form values for one match.
#[derive(Debug, Clone, Default)]
pub struct RawPrediction {
    pub winner: String,
    pub score: String,
    pub joker: bool,
}

/// Validate one prediction. `Ok(None)` means "no prediction".
pub fn parse_prediction(
    m: &MatchInfo,
    raw: &RawPrediction,
) -> Result<Option<PredictionInput>, String> {
    let label = format!(
        "{} – {}",
        m.player1.as_deref().unwrap_or("?"),
        m.player2.as_deref().unwrap_or("?")
    );
    let winner = raw.winner.trim();
    if winner.is_empty() {
        if raw.joker || !raw.score.trim().is_empty() {
            return Err(format!("{label}: kies ook een winnaar."));
        }
        return Ok(None);
    }
    let winner_id = winner
        .parse::<i64>()
        .ok()
        .filter(|id| m.has_player(*id))
        .ok_or_else(|| format!("{label}: kies een van de twee spelers."))?;
    let score = match raw.score.trim() {
        "" => None,
        text => {
            let parsed = text
                .split_once('-')
                .and_then(|(w, l)| Some((w.trim().parse().ok()?, l.trim().parse().ok()?)))
                .filter(|s| possible_scores(m.best_of).contains(s));
            Some(parsed.ok_or_else(|| format!("{label}: ongeldige setstand."))?)
        }
    };
    Ok(Some(PredictionInput {
        match_id: m.id,
        winner_id,
        score,
        joker: raw.joker,
    }))
}

/// Check the joker limit per round: `locked` holds the rounds of jokers that
/// can no longer change, `submitted` the rounds of the new jokers.
pub fn check_jokers(locked: &[i64], submitted: &[i64], per_round: usize) -> Result<(), String> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for round in locked.iter().chain(submitted) {
        *counts.entry(*round).or_default() += 1;
    }
    let mut over: Vec<i64> = counts
        .into_iter()
        .filter(|(_, c)| *c > per_round)
        .map(|(r, _)| r)
        .collect();
    over.sort_unstable();
    match over.first() {
        None => Ok(()),
        Some(round) => {
            let jokers = if per_round == 1 { "joker" } else { "jokers" };
            Err(format!(
                "{}: je mag maar {per_round} {jokers} per ronde inzetten.",
                crate::draw::round_name(*round)
            ))
        }
    }
}

pub async fn matches(db: &SqlitePool, tournament_id: i64) -> Result<Vec<MatchInfo>, sqlx::Error> {
    sqlx::query_as!(
        MatchInfo,
        r#"SELECT m.id AS "id!", m.round, m.slot, m.player1_id, m.player2_id,
                  p1.name AS "player1?", p2.name AS "player2?",
                  m.best_of, m.start_at, m.sets1, m.sets2, m.winner_id, m.status
           FROM matches m
           LEFT JOIN players p1 ON p1.id = m.player1_id
           LEFT JOIN players p2 ON p2.id = m.player2_id
           WHERE m.tournament_id = ?
           ORDER BY m.start_at IS NULL, m.start_at, m.round, m.slot"#,
        tournament_id
    )
    .fetch_all(db)
    .await
}

#[derive(Debug, Clone)]
pub struct Saved {
    pub winner_id: i64,
    pub sets_winner: Option<i64>,
    pub sets_loser: Option<i64>,
    pub joker: bool,
}

pub async fn saved(
    db: &SqlitePool,
    tournament_id: i64,
    user_id: i64,
) -> Result<HashMap<i64, Saved>, sqlx::Error> {
    Ok(sqlx::query!(
        "SELECT p.match_id, p.winner_id, p.sets_winner, p.sets_loser, p.joker
         FROM predictions p JOIN matches m ON m.id = p.match_id
         WHERE m.tournament_id = ? AND p.user_id = ?",
        tournament_id,
        user_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| {
        (
            r.match_id,
            Saved {
                winner_id: r.winner_id,
                sets_winner: r.sets_winner,
                sets_loser: r.sets_loser,
                joker: r.joker,
            },
        )
    })
    .collect())
}

/// Replace the predictions for the given (open) matches. `None` removes one.
pub async fn save(
    db: &SqlitePool,
    user_id: i64,
    changes: &[(i64, Option<PredictionInput>)],
) -> Result<(), sqlx::Error> {
    let updated_at = now();
    let mut tx = db.begin().await?;
    for (match_id, prediction) in changes {
        match prediction {
            Some(p) => {
                let (sets_winner, sets_loser) = p.score.unzip();
                sqlx::query!(
                    "INSERT INTO predictions (user_id, match_id, winner_id, sets_winner, sets_loser, joker, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?)
                     ON CONFLICT (user_id, match_id) DO UPDATE SET
                         winner_id = excluded.winner_id, sets_winner = excluded.sets_winner,
                         sets_loser = excluded.sets_loser, joker = excluded.joker,
                         updated_at = excluded.updated_at",
                    user_id,
                    p.match_id,
                    p.winner_id,
                    sets_winner,
                    sets_loser,
                    p.joker,
                    updated_at
                )
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query!(
                    "DELETE FROM predictions WHERE user_id = ? AND match_id = ?",
                    user_id,
                    match_id
                )
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> MatchInfo {
        MatchInfo {
            id: 1,
            round: 1,
            slot: 1,
            player1_id: Some(10),
            player2_id: Some(20),
            player1: Some("Luke".into()),
            player2: Some("Michael".into()),
            best_of: 5,
            start_at: Some(1000),
            sets1: None,
            sets2: None,
            winner_id: None,
            status: "scheduled".into(),
        }
    }

    fn raw(winner: &str, score: &str, joker: bool) -> RawPrediction {
        RawPrediction {
            winner: winner.into(),
            score: score.into(),
            joker,
        }
    }

    #[test]
    fn open_until_start_or_result() {
        let m = info();
        assert!(m.is_open_at(999));
        assert!(!m.is_open_at(1000));
        assert!(
            !MatchInfo {
                winner_id: Some(10),
                status: "finished".into(),
                ..m.clone()
            }
            .is_open_at(0)
        );
        assert!(
            !MatchInfo {
                player2_id: None,
                ..m.clone()
            }
            .is_open_at(0)
        );
        assert!(
            MatchInfo {
                start_at: None,
                ..m
            }
            .is_open_at(i64::MAX - 1)
        );
    }

    #[test]
    fn reminder_for_the_next_session_only() {
        // 20:00 and 21:15 on one evening, 13:30 the next afternoon.
        let evening = 1_797_015_600;
        let at = |id, start| MatchInfo {
            id,
            start_at: Some(start),
            ..info()
        };
        let list = vec![
            at(1, evening),
            at(2, evening + 4500),
            at(3, evening + 63_000),
            MatchInfo {
                start_at: None,
                ..at(4, 0)
            },
        ];
        let r = reminder(&list, |_| false, evening - 7200).expect("reminder");
        assert_eq!(r.session, "vr 11 dec · avond");
        assert_eq!((r.locks_at, r.missing, r.total), (evening, 2, 2));

        // Only the later match left: its own lock time.
        let r = reminder(&list, |id| id == 1, evening - 7200).expect("reminder");
        assert_eq!((r.locks_at, r.missing), (evening + 4500, 1));

        // All predicted: no reminder, also not for the next day.
        assert_eq!(reminder(&list, |id| id <= 2, evening - 7200), None);

        // Once the evening has started, the next afternoon is up.
        let r = reminder(&list, |_| false, evening + 5000).expect("reminder");
        assert_eq!(r.session, "za 12 dec · middag");

        // Nothing planned: no reminder.
        assert_eq!(reminder(&list[3..], |_| false, 0), None);
    }

    #[test]
    fn time_left_within_a_day() {
        assert_eq!(time_left(0, 30), None);
        assert_eq!(time_left(0, 60).as_deref(), Some("over 1 minuut"));
        assert_eq!(time_left(0, 25 * 60).as_deref(), Some("over 25 minuten"));
        assert_eq!(time_left(0, 90 * 60).as_deref(), Some("over 1 uur"));
        assert_eq!(time_left(0, 5 * 3600 + 59).as_deref(), Some("over 5 uur"));
        assert_eq!(time_left(0, 24 * 3600), None);
    }

    #[test]
    fn scores_per_best_of() {
        assert_eq!(possible_scores(5), vec![(3, 0), (3, 1), (3, 2)]);
        assert_eq!(possible_scores(13).len(), 7);
    }

    #[test]
    fn sessions_split_afternoon_and_evening() {
        // 2026-12-11 12:30 UTC = 13:30 NL; 19:00 UTC = 20:00 NL.
        let (k1, l1) = session_of(Some(1_796_992_200));
        let (k2, l2) = session_of(Some(1_797_015_600));
        assert_eq!(l1, "vr 11 dec · middag");
        assert_eq!(l2, "vr 11 dec · avond");
        assert!(k1 < k2);
        assert_eq!(session_of(None).1, "Nog niet ingepland");
    }

    #[test]
    fn parse_predictions() {
        let m = info();
        assert_eq!(parse_prediction(&m, &raw("", "", false)), Ok(None));
        assert_eq!(
            parse_prediction(&m, &raw("20", "3-1", true)),
            Ok(Some(PredictionInput {
                match_id: 1,
                winner_id: 20,
                score: Some((3, 1)),
                joker: true
            }))
        );
        assert!(parse_prediction(&m, &raw("30", "", false)).is_err());
        assert!(parse_prediction(&m, &raw("10", "4-1", false)).is_err());
        assert!(parse_prediction(&m, &raw("10", "1-3", false)).is_err());
        assert!(parse_prediction(&m, &raw("", "3-0", false)).is_err());
        assert!(parse_prediction(&m, &raw("", "", true)).is_err());
    }

    #[test]
    fn joker_limit_per_round() {
        assert!(check_jokers(&[], &[1, 2], 1).is_ok());
        let err = check_jokers(&[1], &[1], 1).expect_err("two in round 1");
        assert!(err.starts_with("Ronde 1: je mag maar 1 joker per ronde"));
        assert!(check_jokers(&[5], &[5], 2).is_ok());
    }
}
