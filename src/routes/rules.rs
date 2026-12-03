//! `/uitleg`: how the pool works, with the scoring values of the current
//! tournament (they are admin-editable until the deadline). Public, so an
//! invitee can read it before registering; it shows nothing personal.

use askama::Template;
use axum::extract::State;
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{MaybeUser, User};
use crate::csrf::CsrfToken;
use crate::draw::ROUND_NAMES;
use crate::error::AppResult;
use crate::scoring::TIEBREAK_CODE;
use crate::state::AppState;
use crate::time_util::format_dutch_short;
use crate::tournament::{self, CATEGORIES, Scoring};

struct CategoryRow {
    letter: char,
    description: &'static str,
    factor: String,
}

struct RoundRow {
    name: &'static str,
    points: String,
    captain: String,
}

struct BonusRow {
    question: String,
    points: String,
    note: Option<String>,
}

/// Worked examples, computed from the actual values.
struct Examples {
    /// A category D player who wins rounds 1 and 2.
    team_normal: String,
    team_captain: String,
    d_factor: String,
    r1: String,
    r2: String,
    c1: String,
    c2: String,
    /// Correct winner + exact score, without and with joker.
    prediction: String,
    prediction_joker: String,
}

#[derive(Template)]
#[template(path = "rules.html")]
struct RulesPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    tournament_name: Option<String>,
    deadline: Option<String>,
    open: bool,
    picks: usize,
    team_size: usize,
    categories: Vec<CategoryRow>,
    rounds: Vec<RoundRow>,
    correct_winner: String,
    exact_score: String,
    joker: String,
    jokers_per_round: String,
    bonus: Vec<BonusRow>,
    has_tiebreak: bool,
    examples: Examples,
}

/// Points column and an optional explanation under the question.
fn bonus_points(
    points: f64,
    points_near: Option<f64>,
    margin: Option<i64>,
) -> (String, Option<String>) {
    let column = format_number(points);
    let note = match (points_near, margin) {
        (Some(near), Some(margin)) => Some(format!(
            "{column} punten voor wie er het dichtst bij zit, {} voor iedereen binnen {margin}.",
            format_number(near)
        )),
        // The finalists question says "per juiste finalist" itself.
        _ => None,
    };
    (column, note)
}

fn examples(s: &Scoring) -> Examples {
    let (r1, r2) = (s.get("team.round_points.1"), s.get("team.round_points.2"));
    let (c1, c2) = (
        s.get("team.captain_multiplier.1"),
        s.get("team.captain_multiplier.2"),
    );
    // The example player is unseeded with a Tour Card: category E.
    let d = s.get("team.category_factor.E");
    let win = s.get("prediction.correct_winner") + s.get("prediction.exact_score");
    Examples {
        team_normal: format_number((r1 + r2) * d),
        team_captain: format_number(r1 * d * c1 + r2 * d * c2),
        d_factor: format_number(d),
        r1: format_number(r1),
        r2: format_number(r2),
        c1: format_number(c1),
        c2: format_number(c2),
        prediction: format_number(win),
        prediction_joker: format_number(win * s.get("prediction.joker_multiplier")),
    }
}

pub async fn show(
    State(state): State<AppState>,
    MaybeUser(user): MaybeUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let current = tournament::current(&state.db).await?;
    let scoring = match &current {
        Some(t) => tournament::scoring(&state.db, t.id).await?,
        None => Scoring::defaults(),
    };

    let mut bonus = Vec::new();
    let mut has_tiebreak = false;
    if let Some(t) = &current {
        let rows = sqlx::query!(
            r#"SELECT code, question, points, points_near, margin
               FROM bonus_questions WHERE tournament_id = ? AND round IS NULL ORDER BY id"#,
            t.id
        )
        .fetch_all(&state.db)
        .await?;
        for r in rows {
            if r.code.as_deref() == Some(TIEBREAK_CODE) {
                has_tiebreak = true;
                continue;
            }
            let (points, note) = bonus_points(r.points, r.points_near, r.margin);
            bonus.push(BonusRow {
                question: r.question,
                points,
                note,
            });
        }
    } else {
        for q in tournament::BONUS_DEFAULTS {
            if q.code == TIEBREAK_CODE {
                has_tiebreak = true;
                continue;
            }
            let (points, note) = bonus_points(q.points, q.points_near, q.margin);
            bonus.push(BonusRow {
                question: q.question.to_owned(),
                points,
                note,
            });
        }
    }

    let picks = scoring.picks_per_category();
    let categories = CATEGORIES
        .iter()
        .map(|&c| CategoryRow {
            letter: c,
            description: tournament::category_description(c),
            factor: format_number(scoring.get(&format!("team.category_factor.{c}"))),
        })
        .collect();
    let rounds = ROUND_NAMES
        .iter()
        .enumerate()
        .map(|(i, name)| RoundRow {
            name,
            points: format_number(scoring.get(&format!("team.round_points.{}", i + 1))),
            captain: format_number(scoring.get(&format!("team.captain_multiplier.{}", i + 1))),
        })
        .collect();

    render(&RulesPage {
        user: user.as_ref(),
        csrf: csrf.value(),
        tournament_name: current.as_ref().map(|t| t.name.clone()),
        deadline: current.as_ref().map(|t| format_dutch_short(t.deadline_at)),
        open: current
            .as_ref()
            .is_some_and(tournament::Tournament::is_open),
        picks,
        team_size: picks * CATEGORIES.len(),
        categories,
        rounds,
        correct_winner: format_number(scoring.get("prediction.correct_winner")),
        exact_score: format_number(scoring.get("prediction.exact_score")),
        joker: format_number(scoring.get("prediction.joker_multiplier")),
        jokers_per_round: format_number(scoring.get("prediction.jokers_per_round")),
        bonus,
        has_tiebreak,
        examples: examples(&scoring),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_follow_the_default_rules() {
        let e = examples(&Scoring::defaults());
        // Category E (×2) wins round 1 (5) and 2 (10): 30; as captain ×3: 90.
        assert_eq!(e.team_normal, "30");
        assert_eq!(e.team_captain, "90");
        // Winner 2 + exact 3 = 5; joker ×2 = 10.
        assert_eq!(e.prediction, "5");
        assert_eq!(e.prediction_joker, "10");
    }

    #[test]
    fn bonus_point_texts() {
        assert_eq!(bonus_points(25.0, None, None), ("25".to_owned(), None));
        assert_eq!(
            bonus_points(15.0, Some(5.0), Some(25)).1.as_deref(),
            Some("15 punten voor wie er het dichtst bij zit, 5 voor iedereen binnen 25.")
        );
    }
}
