//! Loading the scoring input from the database and maintaining the
//! standings cache. The rules themselves live in `scoring.rs`.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::scoring::{
    self, BonusQuestion, Entry, Input, MatchResult, PredictionEntry, Score, TeamEntry,
    TournamentFacts,
};
use crate::time_util::now;
use crate::tournament;

/// Everything the engine needs, owned.
pub struct Loaded {
    pub scoring: tournament::Scoring,
    pub categories: HashMap<i64, char>,
    pub matches: Vec<MatchResult>,
    pub questions: Vec<BonusQuestion>,
    pub entries: Vec<Entry>,
}

impl Loaded {
    pub fn standings(&self) -> Vec<Score> {
        scoring::standings(&Input {
            scoring: &self.scoring,
            categories: &self.categories,
            matches: &self.matches,
            questions: &self.questions,
            entries: &self.entries,
        })
    }
}

pub async fn facts(db: &SqlitePool, tournament_id: i64) -> Result<TournamentFacts, sqlx::Error> {
    let final_match = sqlx::query!(
        r#"SELECT id AS "id!", player1_id, player2_id, winner_id, status FROM matches
           WHERE tournament_id = ? AND round = 7"#,
        tournament_id
    )
    .fetch_optional(db)
    .await?;
    let totals = sqlx::query!(
        r#"SELECT COALESCE(SUM(s.count_180), 0) AS "total_180s!: i64",
                  MAX(s.highest_finish) AS "highest_finish: i64",
                  COALESCE(MAX(s.nine_darter), 0) AS "nine_darter!: bool"
           FROM match_stats s JOIN matches m ON m.id = s.match_id
           WHERE m.tournament_id = ?"#,
        tournament_id
    )
    .fetch_one(db)
    .await?;

    let mut facts = TournamentFacts {
        total_180s: totals.total_180s,
        highest_finish: totals.highest_finish,
        nine_darter: totals.nine_darter,
        ..TournamentFacts::default()
    };
    if let Some(f) = final_match {
        if let (Some(a), Some(b)) = (f.player1_id, f.player2_id) {
            facts.finalists = Some((a, b));
        }
        if f.status == "finished" {
            facts.champion = f.winner_id;
            let final_180s = sqlx::query!(
                r#"SELECT COUNT(*) AS "rows!: i64", COALESCE(SUM(count_180), 0) AS "total!: i64"
                   FROM match_stats WHERE match_id = ?"#,
                f.id
            )
            .fetch_one(db)
            .await?;
            facts.final_180s = (final_180s.rows > 0).then_some(final_180s.total);
        }
    }
    Ok(facts)
}

pub async fn load(db: &SqlitePool, tournament_id: i64) -> Result<Loaded, sqlx::Error> {
    let scoring = tournament::scoring(db, tournament_id).await?;

    let categories = sqlx::query!(
        r#"SELECT id AS "id!", category FROM players WHERE tournament_id = ?"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.id, r.category.chars().next().unwrap_or('A')))
    .collect();

    let matches = sqlx::query!(
        r#"SELECT id AS "id!", round, player1_id, sets1 AS "sets1!", sets2 AS "sets2!",
                  winner_id AS "winner_id!"
           FROM matches
           WHERE tournament_id = ? AND status = 'finished'
             AND winner_id IS NOT NULL AND sets1 IS NOT NULL AND sets2 IS NOT NULL"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| {
        let (winner_sets, loser_sets) = if r.player1_id == Some(r.winner_id) {
            (r.sets1, r.sets2)
        } else {
            (r.sets2, r.sets1)
        };
        MatchResult {
            id: r.id,
            round: r.round,
            winner_id: r.winner_id,
            winner_sets,
            loser_sets,
        }
    })
    .collect();

    let derived = scoring::derived_answers(&facts(db, tournament_id).await?);
    let questions = sqlx::query!(
        r#"SELECT id AS "id!", code, kind, rule, points, points_near, margin, correct_answer
           FROM bonus_questions WHERE tournament_id = ?"#,
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| BonusQuestion {
        // An answer set by the admin wins over the derived one.
        correct: r
            .correct_answer
            .or_else(|| r.code.as_deref().and_then(|c| derived.get(c).cloned())),
        id: r.id,
        code: r.code,
        kind: r.kind,
        rule: r.rule,
        points: r.points,
        points_near: r.points_near,
        margin: r.margin,
    })
    .collect();

    // Participants: everyone with a team, a prediction or a bonus answer.
    let users = sqlx::query!(
        r#"SELECT u.id AS "id!", u.name FROM users u
           WHERE EXISTS (SELECT 1 FROM teams t WHERE t.user_id = u.id AND t.tournament_id = ?1)
              OR EXISTS (SELECT 1 FROM predictions p JOIN matches m ON m.id = p.match_id
                         WHERE p.user_id = u.id AND m.tournament_id = ?1)
              OR EXISTS (SELECT 1 FROM bonus_answers a JOIN bonus_questions q ON q.id = a.question_id
                         WHERE a.user_id = u.id AND q.tournament_id = ?1)"#,
        tournament_id
    )
    .fetch_all(db)
    .await?;

    let teams = sqlx::query!(
        r#"SELECT id AS "id!", user_id, captain_id, submitted_at FROM teams WHERE tournament_id = ?"#,
        tournament_id
    )
    .fetch_all(db)
    .await?;
    let picks = sqlx::query!(
        "SELECT tp.team_id, tp.player_id FROM team_picks tp
         JOIN teams t ON t.id = tp.team_id WHERE t.tournament_id = ?",
        tournament_id
    )
    .fetch_all(db)
    .await?;
    let mut picks_by_team: HashMap<i64, Vec<i64>> = HashMap::new();
    for p in picks {
        picks_by_team
            .entry(p.team_id)
            .or_default()
            .push(p.player_id);
    }
    let mut team_by_user: HashMap<i64, TeamEntry> = HashMap::new();
    for t in teams {
        team_by_user.insert(
            t.user_id,
            TeamEntry {
                picks: picks_by_team.remove(&t.id).unwrap_or_default(),
                captain_id: t.captain_id,
                submitted_at: t.submitted_at,
            },
        );
    }

    let mut predictions_by_user: HashMap<i64, Vec<PredictionEntry>> = HashMap::new();
    for p in sqlx::query!(
        "SELECT p.user_id, p.match_id, p.winner_id, p.sets_winner, p.sets_loser, p.joker
         FROM predictions p JOIN matches m ON m.id = p.match_id WHERE m.tournament_id = ?",
        tournament_id
    )
    .fetch_all(db)
    .await?
    {
        predictions_by_user
            .entry(p.user_id)
            .or_default()
            .push(PredictionEntry {
                match_id: p.match_id,
                winner_id: p.winner_id,
                sets_winner: p.sets_winner,
                sets_loser: p.sets_loser,
                joker: p.joker,
            });
    }

    let mut answers_by_user: HashMap<i64, HashMap<i64, String>> = HashMap::new();
    for a in sqlx::query!(
        "SELECT a.user_id, a.question_id, a.answer FROM bonus_answers a
         JOIN bonus_questions q ON q.id = a.question_id WHERE q.tournament_id = ?",
        tournament_id
    )
    .fetch_all(db)
    .await?
    {
        answers_by_user
            .entry(a.user_id)
            .or_default()
            .insert(a.question_id, a.answer);
    }

    let entries = users
        .into_iter()
        .map(|u| Entry {
            team: team_by_user.remove(&u.id),
            predictions: predictions_by_user.remove(&u.id).unwrap_or_default(),
            answers: answers_by_user.remove(&u.id).unwrap_or_default(),
            user_id: u.id,
            name: u.name,
        })
        .collect();

    Ok(Loaded {
        scoring,
        categories,
        matches,
        questions,
        entries,
    })
}

/// Recompute the standings and replace the cache. `previous_rank` keeps the
/// rank from before the last change, so refreshing twice keeps the arrows.
pub async fn refresh(db: &SqlitePool, tournament_id: i64) -> Result<Vec<Score>, sqlx::Error> {
    let scores = load(db, tournament_id).await?.standings();
    let old: HashMap<i64, (i64, Option<i64>)> = sqlx::query!(
        "SELECT user_id, rank, previous_rank FROM standings_cache WHERE tournament_id = ?",
        tournament_id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.user_id, (r.rank, r.previous_rank)))
    .collect();

    let updated_at = now();
    let mut tx = db.begin().await?;
    sqlx::query!(
        "DELETE FROM standings_cache WHERE tournament_id = ?",
        tournament_id
    )
    .execute(&mut *tx)
    .await?;
    for s in &scores {
        let previous_rank = match old.get(&s.user_id) {
            Some((rank, _)) if *rank != s.rank => Some(*rank),
            Some((_, previous)) => *previous,
            None => None,
        };
        sqlx::query!(
            "INSERT INTO standings_cache
                 (tournament_id, user_id, points, rank, previous_rank, updated_at,
                  team_points, prediction_points, bonus_points)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
            tournament_id,
            s.user_id,
            s.total,
            s.rank,
            previous_rank,
            updated_at,
            s.team,
            s.predictions,
            s.bonus
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(scores)
}

#[derive(Debug, Clone)]
pub struct CachedRow {
    pub user_id: i64,
    pub name: String,
    pub points: f64,
    pub team_points: f64,
    pub prediction_points: f64,
    pub bonus_points: f64,
    pub rank: i64,
    pub previous_rank: Option<i64>,
}

pub async fn cached(db: &SqlitePool, tournament_id: i64) -> Result<Vec<CachedRow>, sqlx::Error> {
    sqlx::query_as!(
        CachedRow,
        r#"SELECT c.user_id, u.name, c.points, c.team_points, c.prediction_points, c.bonus_points,
                  c.rank, c.previous_rank
           FROM standings_cache c JOIN users u ON u.id = c.user_id
           WHERE c.tournament_id = ?
           ORDER BY c.rank, u.name COLLATE NOCASE"#,
        tournament_id
    )
    .fetch_all(db)
    .await
}
