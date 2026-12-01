use askama::Template;
use axum::extract::State;
use axum::response::Response;

use super::render;
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::state::AppState;
use crate::time_util::format_dutch_short;
use crate::{bonus, team, tournament};

struct Status {
    tournament_name: String,
    open: bool,
    deadline: String,
    has_draw: bool,
    team_complete: bool,
    answered: usize,
    questions: usize,
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    name: &'a str,
    status: Option<Status>,
}

pub async fn index(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let status = match tournament::current(&state.db).await? {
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
    })
}
