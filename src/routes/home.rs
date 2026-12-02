use askama::Template;
use axum::extract::State;
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::state::AppState;
use crate::time_util::format_dutch_short;
use crate::{bonus, standings, team, tournament};

struct Status {
    tournament_name: String,
    open: bool,
    deadline: String,
    has_draw: bool,
    team_complete: bool,
    answered: usize,
    questions: usize,
}

struct StandingRow {
    rank: i64,
    /// Positive: places gained since the previous change.
    movement: i64,
    name: String,
    team: String,
    predictions: String,
    bonus: String,
    total: String,
    me: bool,
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    name: &'a str,
    status: Option<Status>,
    standings: Vec<StandingRow>,
    finished_matches: i64,
}

pub async fn index(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let current = tournament::current(&state.db).await?;
    let (standings, finished_matches) = match &current {
        None => (Vec::new(), 0),
        Some(t) => {
            let finished = sqlx::query_scalar!(
                "SELECT COUNT(*) FROM matches WHERE tournament_id = ? AND status = 'finished'",
                t.id
            )
            .fetch_one(&state.db)
            .await?;
            let rows = standings::cached(&state.db, t.id)
                .await?
                .into_iter()
                .map(|r| StandingRow {
                    rank: r.rank,
                    movement: r.previous_rank.map_or(0, |p| p - r.rank),
                    me: r.user_id == user.id,
                    name: r.name,
                    team: format_number(r.team_points),
                    predictions: format_number(r.prediction_points),
                    bonus: format_number(r.bonus_points),
                    total: format_number(r.points),
                })
                .collect();
            (rows, finished)
        }
    };
    let status = match current {
        None => None,
        Some(t) => {
            let has_draw = sqlx::query_scalar!(
                "SELECT EXISTS (SELECT 1 FROM players WHERE tournament_id = ?)",
                t.id
            )
            .fetch_one(&state.db)
            .await?
                != 0;
            let saved = team::load(&state.db, t.id, user.id).await?;
            let questions = bonus::pre_tournament_questions(&state.db, t.id).await?;
            let answers = bonus::answers(&state.db, t.id, user.id).await?;
            Some(Status {
                open: t.is_open(),
                deadline: format_dutch_short(t.deadline_at),
                tournament_name: t.name,
                has_draw,
                team_complete: saved.submitted_at.is_some() && saved.captain_id.is_some(),
                answered: questions
                    .iter()
                    .filter(|q| answers.contains_key(&q.id))
                    .count(),
                questions: questions.len(),
            })
        }
    };
    render(&HomePage {
        user: Some(&user),
        csrf: csrf.value(),
        name: &user.name,
        status,
        standings,
        finished_matches,
    })
}
