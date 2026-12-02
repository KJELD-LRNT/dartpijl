use askama::Template;
use axum::extract::State;
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::state::AppState;
use crate::time_util::format_dutch_short;
use crate::{bonus, insights, standings, team, tournament};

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
    user_id: i64,
    rank: i64,
    /// Positive: places gained since the previous session.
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
    session: Option<SessionNews>,
}

struct UpsetView {
    winner: String,
    loser: String,
    loser_seed: i64,
    score: String,
    round: &'static str,
    scorers: String,
}

/// News from the latest played session.
struct SessionNews {
    label: String,
    day_winners: String,
    day_points: String,
    upsets: Vec<UpsetView>,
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
                    user_id: r.user_id,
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
    let session = match &current {
        None => None,
        Some(t) => match standings::latest_session(&state.db, t.id).await? {
            None => None,
            Some((label, ids)) => {
                let cached = standings::cached(&state.db, t.id).await?;
                let best = cached
                    .iter()
                    .map(|r| r.session_points)
                    .fold(0.0_f64, f64::max);
                let winners: Vec<String> = cached
                    .iter()
                    .filter(|r| best > 0.0 && (r.session_points - best).abs() < 0.005)
                    .map(|r| r.name.clone())
                    .collect();
                let upsets = insights::upsets(&state.db, t.id, &ids)
                    .await?
                    .into_iter()
                    .map(|u| UpsetView {
                        round: crate::draw::round_name(u.round),
                        scorers: if u.scorers.is_empty() {
                            "niemand".to_owned()
                        } else {
                            u.scorers.join(", ")
                        },
                        winner: u.winner,
                        loser: u.loser,
                        loser_seed: u.loser_seed,
                        score: u.score,
                    })
                    .collect();
                Some(SessionNews {
                    label,
                    day_winners: winners.join(", "),
                    day_points: format_number(best),
                    upsets,
                })
            }
        },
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
        session,
    })
}
