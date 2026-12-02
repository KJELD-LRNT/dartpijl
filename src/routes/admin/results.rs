//! Admin: enter results and stats per match, round by round.

use std::collections::HashMap;

use askama::Template;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::draw::{ROUND_NAMES, round_name};
use crate::error::{AppError, AppResult};
use crate::predictions::{self, MatchInfo};
use crate::results::{self, ResultError, ResultInput, StatInput};
use crate::routes::{format_number, render};
use crate::state::AppState;
use crate::time_util::{parse_dutch_local, to_datetime_local_input};
use crate::{standings, tournament};

/// Stored stats per (match, player): 180's, highest finish, average, nine-darter.
type StoredStats = (i64, Option<i64>, Option<f64>, bool);

#[derive(Default, Clone)]
struct StatView {
    count_180: String,
    highest_finish: String,
    average: String,
    nine_darter: bool,
}

struct PlayerBox {
    name: String,
    sets: String,
    stats: StatView,
    prefix: &'static str,
}

struct MatchCard {
    id: i64,
    slot: i64,
    best_of: i64,
    start_at: String,
    finished: bool,
    complete: bool,
    players: Vec<PlayerBox>,
    error: Option<String>,
}

struct RoundTab {
    round: i64,
    name: &'static str,
    active: bool,
    done: i64,
    total: i64,
}

#[derive(Template)]
#[template(path = "admin/results.html")]
struct ResultsPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    round: i64,
    round_name: &'static str,
    tabs: Vec<RoundTab>,
    cards: Vec<MatchCard>,
    error: Option<String>,
}

#[derive(Deserialize)]
pub struct RoundQuery {
    ronde: Option<i64>,
}

fn stat_view(stats: Option<&StoredStats>) -> StatView {
    match stats {
        None => StatView::default(),
        Some((c, f, a, n)) => StatView {
            count_180: c.to_string(),
            highest_finish: f.map(|f| f.to_string()).unwrap_or_default(),
            average: a.map(format_number).unwrap_or_default(),
            nine_darter: *n,
        },
    }
}

async fn page(
    state: &AppState,
    user: &User,
    csrf: &CsrfToken,
    round: Option<i64>,
    failed: Option<(i64, String)>,
) -> AppResult<Response> {
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(Redirect::to("/admin/toernooi").into_response());
    };
    let matches = predictions::matches(&state.db, t.id).await?;
    if matches.is_empty() {
        return Ok(Redirect::to("/admin/import").into_response());
    }
    // Default: the first round with a playable match without a result.
    let round = round.filter(|r| (1..=7).contains(r)).unwrap_or_else(|| {
        matches
            .iter()
            .filter(|m| m.player1_id.is_some() && m.player2_id.is_some() && m.winner_id.is_none())
            .map(|m| m.round)
            .min()
            .unwrap_or(7)
    });

    let stats: HashMap<(i64, i64), StoredStats> = sqlx::query!(
        "SELECT s.match_id, s.player_id, s.count_180, s.highest_finish, s.average, s.nine_darter
         FROM match_stats s JOIN matches m ON m.id = s.match_id WHERE m.tournament_id = ?",
        t.id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| {
        (
            (r.match_id, r.player_id),
            (r.count_180, r.highest_finish, r.average, r.nine_darter),
        )
    })
    .collect();

    let first_round = matches.iter().map(|m| m.round).min().unwrap_or(1);
    let tabs = (first_round..=7)
        .map(|r| {
            let in_round: Vec<&MatchInfo> = matches.iter().filter(|m| m.round == r).collect();
            RoundTab {
                round: r,
                name: ROUND_NAMES[usize::try_from(r - 1).unwrap_or(0)],
                active: r == round,
                done: i64::try_from(in_round.iter().filter(|m| m.status == "finished").count())
                    .unwrap_or(0),
                total: i64::try_from(in_round.len()).unwrap_or(0),
            }
        })
        .collect();

    let mut in_round: Vec<&MatchInfo> = matches.iter().filter(|m| m.round == round).collect();
    in_round.sort_by_key(|m| m.slot);
    let cards = in_round
        .into_iter()
        .map(|m| {
            let error = failed
                .as_ref()
                .filter(|(id, _)| *id == m.id)
                .map(|(_, e)| e.clone());
            let player =
                |id: Option<i64>, name: &Option<String>, sets: Option<i64>, prefix| PlayerBox {
                    name: name.clone().unwrap_or_else(|| "nog onbekend".to_owned()),
                    sets: sets.map(|s| s.to_string()).unwrap_or_default(),
                    stats: id
                        .map_or_else(StatView::default, |id| stat_view(stats.get(&(m.id, id)))),
                    prefix,
                };
            MatchCard {
                id: m.id,
                slot: m.slot,
                best_of: m.best_of,
                start_at: m.start_at.map(to_datetime_local_input).unwrap_or_default(),
                finished: m.status == "finished",
                complete: m.player1_id.is_some() && m.player2_id.is_some(),
                players: vec![
                    player(m.player1_id, &m.player1, m.sets1, "p1"),
                    player(m.player2_id, &m.player2, m.sets2, "p2"),
                ],
                error,
            }
        })
        .collect();

    render(&ResultsPage {
        user: Some(user),
        csrf: csrf.value(),
        round,
        round_name: round_name(round),
        tabs,
        cards,
        error: None,
    })
}

pub async fn list(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Query(query): Query<RoundQuery>,
) -> AppResult<Response> {
    page(&state, &user, &csrf, query.ronde, None).await
}

fn parse_int(form: &HashMap<String, String>, key: &str) -> Result<Option<i64>, String> {
    match form.get(key).map(|v| v.trim()).unwrap_or("") {
        "" => Ok(None),
        v => v
            .parse()
            .map(Some)
            .map_err(|_| format!("\"{v}\" is geen heel getal.")),
    }
}

fn parse_stats(form: &HashMap<String, String>, prefix: &str) -> Result<StatInput, String> {
    let average = match form
        .get(&format!("{prefix}_avg"))
        .map(|v| v.trim())
        .unwrap_or("")
    {
        "" => None,
        v => Some(
            v.replace(',', ".")
                .parse::<f64>()
                .map_err(|_| format!("\"{v}\" is geen geldig gemiddelde."))?,
        ),
    };
    Ok(StatInput {
        count_180: parse_int(form, &format!("{prefix}_180"))?.unwrap_or(0),
        highest_finish: parse_int(form, &format!("{prefix}_finish"))?,
        average,
        nine_darter: form.contains_key(&format!("{prefix}_nine")),
    })
}

pub async fn save(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(match_id): Path<i64>,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let Some(t) = tournament::current(&state.db).await? else {
        return Err(AppError::NotFound);
    };
    let round = parse_int(&form, "round").ok().flatten();

    let outcome: Result<(), ResultError> = async {
        if form.get("action").map(String::as_str) == Some("clear") {
            return results::clear(&state.db, t.id, user.id, match_id).await;
        }
        // Start time: always saved, so later rounds can be scheduled early.
        let start_raw = form.get("start_at").map_or("", |v| v.trim());
        let start_at = match start_raw {
            "" => None,
            v => Some(
                parse_dutch_local(v)
                    .ok_or_else(|| ResultError::Invalid("Ongeldige starttijd.".to_owned()))?,
            ),
        };
        let current = sqlx::query_scalar!(
            "SELECT start_at FROM matches WHERE id = ? AND tournament_id = ?",
            match_id,
            t.id
        )
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| ResultError::Invalid("Deze partij bestaat niet.".to_owned()))?;
        if current != start_at {
            results::set_start(&state.db, t.id, Some(user.id), match_id, start_at).await?;
        }

        let sets1 = parse_int(&form, "p1_sets").map_err(ResultError::Invalid)?;
        let sets2 = parse_int(&form, "p2_sets").map_err(ResultError::Invalid)?;
        match (sets1, sets2) {
            (None, None) => Ok(()),
            (Some(sets1), Some(sets2)) => {
                let input = ResultInput {
                    sets1,
                    sets2,
                    stats1: parse_stats(&form, "p1").map_err(ResultError::Invalid)?,
                    stats2: parse_stats(&form, "p2").map_err(ResultError::Invalid)?,
                };
                results::save(
                    &state.db,
                    t.id,
                    results::ResultSource::Admin(user.id),
                    match_id,
                    &input,
                )
                .await
            }
            _ => Err(ResultError::Invalid(
                "Vul de sets van beide spelers in.".to_owned(),
            )),
        }
    }
    .await;

    match outcome {
        Ok(()) => {
            standings::refresh(&state.db, t.id).await?;
            let round = round.map(|r| format!("?ronde={r}")).unwrap_or_default();
            Ok(Redirect::to(&format!("/admin/uitslagen{round}#partij-{match_id}")).into_response())
        }
        Err(ResultError::Invalid(message)) => {
            page(&state, &user, &csrf, round, Some((match_id, message))).await
        }
        Err(ResultError::Database(err)) => Err(err.into()),
    }
}
