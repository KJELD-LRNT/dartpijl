//! Entering match results: validation (pure) and saving, including moving
//! the winner into the next match. Messages are Dutch (shown to the admin).

use sqlx::SqlitePool;

use crate::bonus::IMPOSSIBLE_FINISHES;
use crate::time_util::now;

/// Sets needed to win a best-of-`best_of` match.
pub fn sets_to_win(best_of: i64) -> i64 {
    best_of / 2 + 1
}

/// Check a set score. Returns `true` when player 1 won.
pub fn validate_score(best_of: i64, sets1: i64, sets2: i64) -> Result<bool, String> {
    let needed = sets_to_win(best_of);
    let valid = |w: i64, l: i64| w == needed && (0..needed).contains(&l);
    if valid(sets1, sets2) {
        Ok(true)
    } else if valid(sets2, sets1) {
        Ok(false)
    } else {
        Err(format!(
            "Ongeldige setstand {sets1}-{sets2}: in een best of {best_of} wint wie als eerste {needed} sets heeft."
        ))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatInput {
    pub count_180: i64,
    pub highest_finish: Option<i64>,
    pub average: Option<f64>,
    pub nine_darter: bool,
}

pub fn validate_stats(name: &str, stats: &StatInput) -> Result<(), String> {
    if !(0..=200).contains(&stats.count_180) {
        return Err(format!("{name}: aantal 180's moet tussen 0 en 200 liggen."));
    }
    if let Some(f) = stats.highest_finish
        && (!(2..=170).contains(&f) || IMPOSSIBLE_FINISHES.contains(&f))
    {
        return Err(format!("{name}: {f} is geen mogelijke uitgooi."));
    }
    if let Some(a) = stats.average
        && !(a.is_finite() && (0.0..=180.0).contains(&a))
    {
        return Err(format!(
            "{name}: het gemiddelde moet tussen 0 en 180 liggen."
        ));
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ResultError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

pub struct ResultInput {
    pub sets1: i64,
    pub sets2: i64,
    pub stats1: StatInput,
    pub stats2: StatInput,
}

struct MatchRow {
    id: i64,
    slot: i64,
    player1_id: Option<i64>,
    player2_id: Option<i64>,
    best_of: i64,
    winner_id: Option<i64>,
    next_match_id: Option<i64>,
}

async fn load_match(
    tx: &mut sqlx::SqliteConnection,
    tournament_id: i64,
    match_id: i64,
) -> Result<MatchRow, ResultError> {
    sqlx::query_as!(
        MatchRow,
        r#"SELECT id AS "id!", slot, player1_id, player2_id, best_of, winner_id, next_match_id
           FROM matches WHERE id = ? AND tournament_id = ?"#,
        match_id,
        tournament_id
    )
    .fetch_optional(tx)
    .await?
    .ok_or_else(|| ResultError::Invalid("Deze partij bestaat niet.".to_owned()))
}

/// Put `player` (or nobody) in the right slot of the next match. Fails when
/// the next match already has a result that depends on the old winner.
async fn set_next_player(
    tx: &mut sqlx::SqliteConnection,
    m: &MatchRow,
    old_winner: Option<i64>,
    new_winner: Option<i64>,
) -> Result<(), ResultError> {
    let Some(next_id) = m.next_match_id else {
        return Ok(());
    };
    if old_winner == new_winner {
        return Ok(());
    }
    let next = sqlx::query!(
        "SELECT status, player1_id, player2_id FROM matches WHERE id = ?",
        next_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if next.status == "finished" {
        return Err(ResultError::Invalid(
            "De volgende partij heeft al een uitslag. Wis die eerst voordat je deze winnaar wijzigt."
                .to_owned(),
        ));
    }
    // Odd slots feed player 1 of the next match, even slots player 2.
    if m.slot % 2 == 1 {
        sqlx::query!(
            "UPDATE matches SET player1_id = ? WHERE id = ?",
            new_winner,
            next_id
        )
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query!(
            "UPDATE matches SET player2_id = ? WHERE id = ?",
            new_winner,
            next_id
        )
        .execute(&mut *tx)
        .await?;
    }
    // Predictions on the next match for a player who is no longer in it.
    if let Some(old) = old_winner {
        sqlx::query!(
            "DELETE FROM predictions WHERE match_id = ? AND winner_id = ?",
            next_id,
            old
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Who saves a result. An admin's result is never overwritten by the sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultSource {
    Admin(i64),
    Sync,
}

impl ResultSource {
    fn user_id(self) -> Option<i64> {
        match self {
            ResultSource::Admin(id) => Some(id),
            ResultSource::Sync => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            ResultSource::Admin(_) => "admin",
            ResultSource::Sync => "sync",
        }
    }
}

async fn audit(
    tx: &mut sqlx::SqliteConnection,
    admin_id: Option<i64>,
    action: &str,
    match_id: i64,
    details: &str,
) -> Result<(), sqlx::Error> {
    let ts = now();
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, ?, 'match', CAST(? AS TEXT), ?, ?)",
        admin_id,
        action,
        match_id,
        details,
        ts
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Save a result and its stats, and advance the winner.
pub async fn save(
    db: &SqlitePool,
    tournament_id: i64,
    source: ResultSource,
    match_id: i64,
    input: &ResultInput,
) -> Result<(), ResultError> {
    let mut tx = db.begin().await?;
    let m = load_match(&mut tx, tournament_id, match_id).await?;
    let (Some(p1), Some(p2)) = (m.player1_id, m.player2_id) else {
        return Err(ResultError::Invalid(
            "Deze partij heeft nog geen twee spelers.".to_owned(),
        ));
    };
    let player1_won =
        validate_score(m.best_of, input.sets1, input.sets2).map_err(ResultError::Invalid)?;
    validate_stats("Speler 1", &input.stats1).map_err(ResultError::Invalid)?;
    validate_stats("Speler 2", &input.stats2).map_err(ResultError::Invalid)?;
    let winner = if player1_won { p1 } else { p2 };
    let source_str = source.as_str();

    set_next_player(&mut tx, &m, m.winner_id, Some(winner)).await?;
    sqlx::query!(
        "UPDATE matches SET sets1 = ?, sets2 = ?, winner_id = ?, status = 'finished', result_source = ?
         WHERE id = ?",
        input.sets1,
        input.sets2,
        winner,
        source_str,
        m.id
    )
    .execute(&mut *tx)
    .await?;
    for (player, stats) in [(p1, &input.stats1), (p2, &input.stats2)] {
        sqlx::query!(
            "INSERT INTO match_stats (match_id, player_id, count_180, highest_finish, average, nine_darter)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT (match_id, player_id) DO UPDATE SET
                 count_180 = excluded.count_180, highest_finish = excluded.highest_finish,
                 average = excluded.average, nine_darter = excluded.nine_darter",
            m.id,
            player,
            stats.count_180,
            stats.highest_finish,
            stats.average,
            stats.nine_darter
        )
        .execute(&mut *tx)
        .await?;
    }
    let details = format!(
        "{}-{} (was winnaar {:?}), 180's {}/{}",
        input.sets1, input.sets2, m.winner_id, input.stats1.count_180, input.stats2.count_180
    );
    let action = match source {
        ResultSource::Admin(_) => "save_result",
        ResultSource::Sync => "sync_result",
    };
    audit(&mut tx, source.user_id(), action, m.id, &details).await?;
    tx.commit().await?;
    Ok(())
}

/// Remove a result (e.g. entered on the wrong match).
pub async fn clear(
    db: &SqlitePool,
    tournament_id: i64,
    admin_id: i64,
    match_id: i64,
) -> Result<(), ResultError> {
    let mut tx = db.begin().await?;
    let m = load_match(&mut tx, tournament_id, match_id).await?;
    set_next_player(&mut tx, &m, m.winner_id, None).await?;
    sqlx::query!(
        "UPDATE matches SET sets1 = NULL, sets2 = NULL, winner_id = NULL, status = 'scheduled',
             result_source = NULL WHERE id = ?",
        m.id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM match_stats WHERE match_id = ?", m.id)
        .execute(&mut *tx)
        .await?;
    let details = format!("was winnaar {:?}", m.winner_id);
    audit(&mut tx, Some(admin_id), "clear_result", m.id, &details).await?;
    tx.commit().await?;
    Ok(())
}

/// Change the start time of a match (locks predictions at that moment).
pub async fn set_start(
    db: &SqlitePool,
    tournament_id: i64,
    admin_id: Option<i64>,
    match_id: i64,
    start_at: Option<i64>,
) -> Result<(), ResultError> {
    let mut tx = db.begin().await?;
    let m = load_match(&mut tx, tournament_id, match_id).await?;
    sqlx::query!(
        "UPDATE matches SET start_at = ? WHERE id = ?",
        start_at,
        m.id
    )
    .execute(&mut *tx)
    .await?;
    let details = format!("start_at={start_at:?}");
    audit(&mut tx, admin_id, "set_start", m.id, &details).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_needed() {
        assert_eq!(sets_to_win(5), 3);
        assert_eq!(sets_to_win(7), 4);
        assert_eq!(sets_to_win(13), 7);
    }

    #[test]
    fn valid_and_invalid_scores() {
        assert_eq!(validate_score(5, 3, 0), Ok(true));
        assert_eq!(validate_score(5, 2, 3), Ok(false));
        assert_eq!(validate_score(13, 7, 6), Ok(true));
        assert!(validate_score(5, 3, 3).is_err());
        assert!(validate_score(5, 4, 1).is_err());
        assert!(validate_score(5, 2, 1).is_err());
        assert!(validate_score(5, -1, 3).is_err());
    }

    #[test]
    fn stats_bounds() {
        let ok = StatInput {
            count_180: 12,
            highest_finish: Some(170),
            average: Some(101.5),
            nine_darter: true,
        };
        assert!(validate_stats("A", &ok).is_ok());
        let bad = |s: StatInput| validate_stats("A", &s).is_err();
        assert!(bad(StatInput {
            count_180: -1,
            ..ok.clone()
        }));
        assert!(bad(StatInput {
            highest_finish: Some(169),
            ..ok.clone()
        }));
        assert!(bad(StatInput {
            highest_finish: Some(1),
            ..ok.clone()
        }));
        assert!(bad(StatInput {
            average: Some(181.0),
            ..ok.clone()
        }));
        assert!(validate_stats("A", &StatInput::default()).is_ok());
    }
}
