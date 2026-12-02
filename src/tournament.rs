//! Tournaments, their scoring configuration and the built-in bonus questions.

use std::collections::HashMap;

use sqlx::SqlitePool;

use crate::time_util::now;

pub const CATEGORIES: [char; 6] = ['A', 'B', 'C', 'D', 'E', 'F'];

/// Dutch description of a category, shown on the team screen.
pub fn category_description(category: char) -> &'static str {
    match category {
        'A' => "Reekshoofden 1–8",
        'B' => "Reekshoofden 9–16",
        'C' => "Reekshoofden 17–32",
        'D' => "Ongeplaatst, met Tour Card",
        'E' => "Tour-kwalificanten",
        'F' => "Regionale kwalificanten en debutanten",
        _ => "",
    }
}

#[derive(Debug, Clone)]
pub struct Tournament {
    pub id: i64,
    pub name: String,
    pub start_at: i64,
    pub deadline_at: i64,
    pub locked: bool,
}

impl Tournament {
    /// Whether teams, scoring and pre-tournament bonus answers can still change.
    pub fn is_open_at(&self, ts: i64) -> bool {
        !self.locked && ts < self.deadline_at
    }

    pub fn is_open(&self) -> bool {
        self.is_open_at(now())
    }
}

/// The current tournament: the most recently created one.
pub async fn current(db: &SqlitePool) -> Result<Option<Tournament>, sqlx::Error> {
    sqlx::query_as!(
        Tournament,
        r#"SELECT id AS "id!", name, start_at, deadline_at, locked
           FROM tournaments ORDER BY id DESC LIMIT 1"#
    )
    .fetch_optional(db)
    .await
}

// ---------------------------------------------------------------------------
// Scoring configuration
// ---------------------------------------------------------------------------

/// One configurable number: key, Dutch label for the admin screen, default.
pub struct ScoringDefault {
    pub key: &'static str,
    pub label: &'static str,
    pub value: f64,
}

const fn d(key: &'static str, label: &'static str, value: f64) -> ScoringDefault {
    ScoringDefault { key, label, value }
}

pub const SCORING_DEFAULTS: &[ScoringDefault] = &[
    d("team.picks_per_category", "Spelers per categorie", 2.0),
    d("team.round_points.1", "Ronde 1 gewonnen", 5.0),
    d("team.round_points.2", "Ronde 2 gewonnen", 10.0),
    d("team.round_points.3", "Ronde 3 gewonnen", 15.0),
    d("team.round_points.4", "Ronde 4 gewonnen", 20.0),
    d("team.round_points.5", "Kwartfinale gewonnen", 30.0),
    d("team.round_points.6", "Halve finale gewonnen", 40.0),
    d(
        "team.round_points.7",
        "Finale gewonnen (wereldkampioen)",
        60.0,
    ),
    d("team.captain_multiplier.1", "Aanvoerder ronde 1 (×)", 3.0),
    d("team.captain_multiplier.2", "Aanvoerder ronde 2 (×)", 3.0),
    d("team.captain_multiplier.3", "Aanvoerder ronde 3 (×)", 3.0),
    d("team.captain_multiplier.4", "Aanvoerder ronde 4 (×)", 3.0),
    d(
        "team.captain_multiplier.5",
        "Aanvoerder kwartfinale (×)",
        4.0,
    ),
    d(
        "team.captain_multiplier.6",
        "Aanvoerder halve finale (×)",
        4.0,
    ),
    d("team.captain_multiplier.7", "Aanvoerder finale (×)", 4.0),
    d("team.category_factor.A", "Categoriefactor A (×)", 1.0),
    d("team.category_factor.B", "Categoriefactor B (×)", 1.25),
    d("team.category_factor.C", "Categoriefactor C (×)", 1.5),
    d("team.category_factor.D", "Categoriefactor D (×)", 2.0),
    d("team.category_factor.E", "Categoriefactor E (×)", 2.5),
    d("team.category_factor.F", "Categoriefactor F (×)", 3.0),
    d(
        "prediction.correct_winner",
        "Voorspelling: juiste winnaar",
        2.0,
    ),
    d(
        "prediction.exact_score",
        "Voorspelling: exacte setstand (extra)",
        3.0,
    ),
    d("prediction.joker_multiplier", "Joker (×)", 2.0),
    d("prediction.jokers_per_round", "Jokers per ronde", 1.0),
];

pub fn scoring_label(key: &str) -> &'static str {
    SCORING_DEFAULTS
        .iter()
        .find(|s| s.key == key)
        .map_or("", |s| s.label)
}

/// Scoring values for a tournament, falling back to the defaults.
#[derive(Debug, Clone)]
pub struct Scoring(HashMap<String, f64>);

impl Scoring {
    pub fn new(values: HashMap<String, f64>) -> Self {
        Self(values)
    }

    /// Only the built-in defaults.
    pub fn defaults() -> Self {
        Self(HashMap::new())
    }

    pub fn get(&self, key: &str) -> f64 {
        self.0.get(key).copied().unwrap_or_else(|| {
            SCORING_DEFAULTS
                .iter()
                .find(|s| s.key == key)
                .map_or(0.0, |s| s.value)
        })
    }

    pub fn picks_per_category(&self) -> usize {
        // Clamped to something sensible; the value is admin-editable.
        let value = self.get("team.picks_per_category").round().clamp(1.0, 10.0);
        // Safe: clamped to 1..=10.
        value as usize
    }
}

pub async fn scoring(db: &SqlitePool, tournament_id: i64) -> Result<Scoring, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT key, value FROM scoring WHERE tournament_id = ?",
        tournament_id
    )
    .fetch_all(db)
    .await?;
    Ok(Scoring(
        rows.into_iter().map(|r| (r.key, r.value)).collect(),
    ))
}

// ---------------------------------------------------------------------------
// Built-in bonus questions
// ---------------------------------------------------------------------------

pub struct BonusDefault {
    pub code: &'static str,
    pub question: &'static str,
    pub kind: &'static str,
    pub rule: &'static str,
    pub points: f64,
    pub points_near: Option<f64>,
    pub margin: Option<i64>,
}

pub const BONUS_DEFAULTS: &[BonusDefault] = &[
    BonusDefault {
        code: "champion",
        question: "Wie wordt wereldkampioen?",
        kind: "player",
        rule: "exact",
        points: 25.0,
        points_near: None,
        margin: None,
    },
    BonusDefault {
        code: "finalists",
        question: "Wie staan er in de finale? (punten per juiste finalist)",
        kind: "two_players",
        rule: "exact",
        points: 10.0,
        points_near: None,
        margin: None,
    },
    BonusDefault {
        code: "surprise",
        question: "Grootste verrassing: wie is de laagst geplaatste speler in de kwartfinale?",
        kind: "player",
        rule: "exact",
        points: 10.0,
        points_near: None,
        margin: None,
    },
    BonusDefault {
        code: "total_180s",
        question: "Hoeveel 180's worden er in totaal gegooid? (record: 1.127)",
        kind: "number",
        rule: "closest",
        points: 15.0,
        points_near: Some(5.0),
        margin: Some(25),
    },
    BonusDefault {
        code: "highest_finish",
        question: "Wat wordt de hoogste uitgooi van het toernooi?",
        kind: "number",
        rule: "exact",
        points: 10.0,
        points_near: None,
        margin: None,
    },
    BonusDefault {
        code: "nine_darter",
        question: "Valt er een negendarter?",
        kind: "yes_no",
        rule: "exact",
        points: 5.0,
        points_near: None,
        margin: None,
    },
    BonusDefault {
        code: "tiebreak_final_180s",
        question: "Tiebreaker: hoeveel 180's worden er in de finale gegooid?",
        kind: "number",
        rule: "closest",
        points: 0.0,
        points_near: None,
        margin: None,
    },
];

/// Create a tournament with the default scoring values and bonus questions.
pub async fn create_with_defaults(
    db: &SqlitePool,
    name: &str,
    start_at: i64,
    deadline_at: i64,
) -> Result<i64, sqlx::Error> {
    let created_at = now();
    let mut tx = db.begin().await?;
    let id = sqlx::query_scalar!(
        r#"INSERT INTO tournaments (name, start_at, deadline_at, created_at)
           VALUES (?, ?, ?, ?) RETURNING id AS "id!""#,
        name,
        start_at,
        deadline_at,
        created_at
    )
    .fetch_one(&mut *tx)
    .await?;

    for s in SCORING_DEFAULTS {
        sqlx::query!(
            "INSERT INTO scoring (tournament_id, key, value) VALUES (?, ?, ?)",
            id,
            s.key,
            s.value
        )
        .execute(&mut *tx)
        .await?;
    }

    for (order, q) in (0_i64..).zip(BONUS_DEFAULTS) {
        sqlx::query!(
            "INSERT INTO bonus_questions
                 (tournament_id, code, question, kind, rule, points, points_near, margin,
                  closes_at, sort_order)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            id,
            q.code,
            q.question,
            q.kind,
            q.rule,
            q.points,
            q.points_near,
            q.margin,
            deadline_at,
            order
        )
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_until_deadline_unless_locked() {
        let mut t = Tournament {
            id: 1,
            name: "WK".into(),
            start_at: 100,
            deadline_at: 100,
            locked: false,
        };
        assert!(t.is_open_at(99));
        assert!(!t.is_open_at(100));
        t.locked = true;
        assert!(!t.is_open_at(99));
    }

    #[test]
    fn scoring_falls_back_to_defaults() {
        let scoring = Scoring(HashMap::from([("team.round_points.1".to_owned(), 7.0)]));
        assert_eq!(scoring.get("team.round_points.1"), 7.0);
        assert_eq!(scoring.get("team.round_points.7"), 60.0);
        assert_eq!(scoring.picks_per_category(), 2);
        assert_eq!(scoring.get("unknown"), 0.0);
    }

    #[test]
    fn every_default_has_a_label_and_unique_key() {
        let mut keys: Vec<_> = SCORING_DEFAULTS.iter().map(|s| s.key).collect();
        assert!(SCORING_DEFAULTS.iter().all(|s| !s.label.is_empty()));
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), SCORING_DEFAULTS.len());
    }
}
