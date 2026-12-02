//! Read-only views on the pool: upsets, most-picked players and the points
//! breakdown of one participant. Pure helpers are tested here; the rest
//! only queries.

use std::collections::{HashMap, HashSet};

use sqlx::SqlitePool;

use crate::scoring::{self, prediction_points, team_match_points};
use crate::standings::Loaded;

// ---------------------------------------------------------------------------
// Upsets
// ---------------------------------------------------------------------------

/// An upset: an unseeded player beats a seed.
pub fn is_upset(winner_seed: Option<i64>, loser_seed: Option<i64>) -> bool {
    winner_seed.is_none() && loser_seed.is_some()
}

#[derive(Debug, Clone)]
pub struct Upset {
    pub match_id: i64,
    pub round: i64,
    pub winner: String,
    pub loser: String,
    pub loser_seed: i64,
    /// "3-1" from the winner's perspective.
    pub score: String,
    /// Participants with the winner in their team.
    pub scorers: Vec<String>,
}

pub async fn upsets(
    db: &SqlitePool,
    tournament_id: i64,
    match_ids: &HashSet<i64>,
) -> Result<Vec<Upset>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"SELECT m.id AS "id!", m.round, m.sets1 AS "sets1!", m.sets2 AS "sets2!",
                  m.winner_id AS "winner_id!", m.player1_id,
                  w.name AS winner, w.seed AS winner_seed,
                  l.name AS loser, l.seed AS loser_seed
           FROM matches m
           JOIN players w ON w.id = m.winner_id
           JOIN players l ON l.id = CASE WHEN m.player1_id = m.winner_id
                                         THEN m.player2_id ELSE m.player1_id END
           WHERE m.tournament_id = ? AND m.status = 'finished'
             AND m.sets1 IS NOT NULL AND m.sets2 IS NOT NULL
           ORDER BY m.start_at, m.slot"#,
        tournament_id
    )
    .fetch_all(db)
    .await?;
    let mut upsets = Vec::new();
    for r in rows {
        if !match_ids.contains(&r.id) || !is_upset(r.winner_seed, r.loser_seed) {
            continue;
        }
        let (w, l) = if r.player1_id == Some(r.winner_id) {
            (r.sets1, r.sets2)
        } else {
            (r.sets2, r.sets1)
        };
        let scorers = sqlx::query_scalar!(
            "SELECT u.name FROM team_picks tp
             JOIN teams t ON t.id = tp.team_id
             JOIN users u ON u.id = t.user_id
             WHERE t.tournament_id = ? AND tp.player_id = ?
             ORDER BY u.name COLLATE NOCASE",
            tournament_id,
            r.winner_id
        )
        .fetch_all(db)
        .await?;
        upsets.push(Upset {
            match_id: r.id,
            round: r.round,
            winner: r.winner,
            loser: r.loser,
            loser_seed: r.loser_seed.unwrap_or(0),
            score: format!("{w}-{l}"),
            scorers,
        });
    }
    Ok(upsets)
}

// ---------------------------------------------------------------------------
// Most-picked players
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Popularity {
    pub player_id: i64,
    pub name: String,
    pub country: Option<String>,
    pub seed: Option<i64>,
    pub category: String,
    pub picks: i64,
    pub captains: i64,
    /// Round in which the player lost, if any.
    pub eliminated_in: Option<i64>,
    /// Highest round won.
    pub best_round_won: Option<i64>,
}

pub async fn popularity(
    db: &SqlitePool,
    tournament_id: i64,
) -> Result<Vec<Popularity>, sqlx::Error> {
    sqlx::query_as!(
        Popularity,
        r#"SELECT p.id AS "player_id!", p.name, p.country, p.seed, p.category,
              (SELECT COUNT(*) FROM team_picks tp JOIN teams t ON t.id = tp.team_id
               WHERE tp.player_id = p.id AND t.submitted_at IS NOT NULL) AS "picks!: i64",
              (SELECT COUNT(*) FROM teams t
               WHERE t.captain_id = p.id AND t.submitted_at IS NOT NULL) AS "captains!: i64",
              (SELECT MIN(m.round) FROM matches m
               WHERE m.status = 'finished' AND m.winner_id IS NOT p.id
                 AND (m.player1_id = p.id OR m.player2_id = p.id)) AS "eliminated_in: i64",
              (SELECT MAX(m.round) FROM matches m
               WHERE m.status = 'finished' AND m.winner_id = p.id) AS "best_round_won: i64"
           FROM players p WHERE p.tournament_id = ?
           ORDER BY 6 DESC, 7 DESC, p.seed IS NULL, p.seed, p.name"#,
        tournament_id
    )
    .fetch_all(db)
    .await
}

/// Share as a whole percentage, e.g. 7 of 12 → 58.
pub fn percentage(part: i64, total: i64) -> i64 {
    if total <= 0 {
        return 0;
    }
    (part * 100 + total / 2) / total
}

// ---------------------------------------------------------------------------
// Breakdown of one participant
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TeamLine {
    pub player_id: i64,
    pub captain: bool,
    /// (round, points) per match won.
    pub wins: Vec<(i64, f64)>,
    pub points: f64,
}

#[derive(Debug, Clone, Default)]
pub struct Breakdown {
    pub team: Vec<TeamLine>,
    /// match id -> points (joker included) for finished matches.
    pub predictions: HashMap<i64, f64>,
    /// question id -> points.
    pub bonus: HashMap<i64, f64>,
}

/// Points per team player, prediction and bonus question for one user,
/// using the same rules as the standings.
pub fn breakdown(loaded: &Loaded, user_id: i64) -> Breakdown {
    let Some(entry) = loaded.entries.iter().find(|e| e.user_id == user_id) else {
        return Breakdown::default();
    };
    let mut result = Breakdown::default();
    if let Some(team) = &entry.team {
        for player in &team.picks {
            let captain = team.captain_id == Some(*player);
            let category = loaded.categories.get(player).copied().unwrap_or('A');
            let mut wins: Vec<(i64, f64)> = loaded
                .matches
                .iter()
                .filter(|m| m.winner_id == *player)
                .map(|m| {
                    (
                        m.round,
                        team_match_points(&loaded.scoring, m.round, category, captain),
                    )
                })
                .collect();
            wins.sort_by_key(|(round, _)| *round);
            result.team.push(TeamLine {
                player_id: *player,
                captain,
                points: wins.iter().map(|(_, p)| p).sum(),
                wins,
            });
        }
    }
    let multiplier = loaded.scoring.get("prediction.joker_multiplier");
    for p in &entry.predictions {
        if let Some(m) = loaded.matches.iter().find(|m| m.id == p.match_id) {
            let base = prediction_points(&loaded.scoring, p, m);
            result
                .predictions
                .insert(p.match_id, if p.joker { base * multiplier } else { base });
        }
    }
    for q in &loaded.questions {
        let answers: Vec<(i64, &str)> = loaded
            .entries
            .iter()
            .filter_map(|e| e.answers.get(&q.id).map(|a| (e.user_id, a.as_str())))
            .collect();
        if let Some(points) = scoring::bonus_question_points(q, &answers).get(&user_id) {
            result.bonus.insert(q.id, *points);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsets_are_unseeded_beating_seeded() {
        assert!(is_upset(None, Some(1)));
        assert!(!is_upset(Some(20), Some(1)));
        assert!(!is_upset(None, None));
        assert!(!is_upset(Some(1), None));
    }

    #[test]
    fn percentages_round_half_up() {
        assert_eq!(percentage(7, 12), 58);
        assert_eq!(percentage(1, 8), 13);
        assert_eq!(percentage(0, 0), 0);
        assert_eq!(percentage(12, 12), 100);
    }
}
