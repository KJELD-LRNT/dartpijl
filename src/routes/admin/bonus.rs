//! Admin: bonus questions. Set correct answers (needed for "biggest
//! surprise", optional override for the derived ones) and manage the round
//! bonus questions.

use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};

use crate::auth::{AdminUser, User};
use crate::bonus::{self, Question, RawAnswer};
use crate::csrf::CsrfToken;
use crate::draw::{ROUND_NAMES, round_name};
use crate::error::{AppError, AppResult};
use crate::routes::{format_number, render};
use crate::scoring;
use crate::state::AppState;
use crate::time_util::{format_dutch, now, parse_dutch_local};
use crate::{standings, tournament};

struct PlayerChoice {
    id: String,
    label: String,
}

struct QuestionRow {
    id: i64,
    question: String,
    kind: String,
    group: String,
    points: String,
    closes_at: String,
    answers: i64,
    /// Admin-set answer (encoded), split for the form.
    first: String,
    second: String,
    /// Human-readable stored and derived answers.
    stored: Option<String>,
    derived: Option<String>,
    deletable: bool,
}

#[derive(Template)]
#[template(path = "admin/bonus.html")]
struct BonusAdminPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    questions: Vec<QuestionRow>,
    players: Vec<PlayerChoice>,
    rounds: Vec<(i64, &'static str)>,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

fn readable(kind: &str, answer: &str, names: &HashMap<i64, String>) -> String {
    let name = |id: &str| {
        id.trim()
            .parse::<i64>()
            .ok()
            .and_then(|id| names.get(&id).cloned())
            .unwrap_or_else(|| id.to_owned())
    };
    match kind {
        "player" => name(answer),
        "two_players" => answer.split(',').map(name).collect::<Vec<_>>().join(" en "),
        "yes_no" if answer == "yes" => "ja".to_owned(),
        "yes_no" => "nee".to_owned(),
        _ => answer.to_owned(),
    }
}

async fn page(
    state: &AppState,
    user: &User,
    csrf: &CsrfToken,
    errors: Vec<String>,
    notice: Option<&str>,
) -> AppResult<Response> {
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(Redirect::to("/admin/toernooi").into_response());
    };
    let players = sqlx::query!(
        r#"SELECT id AS "id!", name, seed FROM players WHERE tournament_id = ? ORDER BY name"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?;
    let names: HashMap<i64, String> = players.iter().map(|p| (p.id, p.name.clone())).collect();
    let derived = scoring::derived_answers(&standings::facts(&state.db, t.id).await?);
    let stored: HashMap<i64, Option<String>> = sqlx::query!(
        r#"SELECT id AS "id!", correct_answer FROM bonus_questions WHERE tournament_id = ?"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| (r.id, r.correct_answer))
    .collect();
    let counts: HashMap<i64, i64> = sqlx::query!(
        r#"SELECT a.question_id AS "id!", COUNT(*) AS "n!: i64" FROM bonus_answers a
           JOIN bonus_questions q ON q.id = a.question_id
           WHERE q.tournament_id = ? GROUP BY a.question_id"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| (r.id, r.n))
    .collect();

    let questions = bonus::all_questions(&state.db, t.id)
        .await?
        .into_iter()
        .map(|q| {
            let stored_answer = stored.get(&q.id).cloned().flatten();
            let (first, second) = match stored_answer.as_deref().map(|a| a.split_once(',')) {
                Some(Some((a, b))) if q.kind == "two_players" => (a.to_owned(), b.to_owned()),
                _ => (stored_answer.clone().unwrap_or_default(), String::new()),
            };
            QuestionRow {
                id: q.id,
                group: q.round.map_or_else(
                    || "Vooraf".to_owned(),
                    |r| format!("Rondebonus · {}", round_name(r)),
                ),
                points: format_number(q.points),
                closes_at: format_dutch(q.closes_at),
                answers: counts.get(&q.id).copied().unwrap_or(0),
                stored: stored_answer
                    .as_deref()
                    .map(|a| readable(&q.kind, a, &names)),
                derived: q
                    .code
                    .as_deref()
                    .and_then(|c| derived.get(c))
                    .map(|a| readable(&q.kind, a, &names)),
                deletable: q.round.is_some(),
                first,
                second,
                question: q.question,
                kind: q.kind,
            }
        })
        .collect();

    render(&BonusAdminPage {
        user: Some(user),
        csrf: csrf.value(),
        questions,
        players: players
            .into_iter()
            .map(|p| PlayerChoice {
                id: p.id.to_string(),
                label: match p.seed {
                    Some(seed) => format!("{} ({seed})", p.name),
                    None => p.name,
                },
            })
            .collect(),
        rounds: (1_i64..).zip(ROUND_NAMES).collect(),
        errors,
        notice,
    })
}

pub async fn list(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    page(&state, &user, &csrf, Vec::new(), None).await
}

async fn audit(
    state: &AppState,
    user_id: i64,
    action: &str,
    question_id: i64,
    details: &str,
) -> Result<(), sqlx::Error> {
    let ts = now();
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, ?, 'bonus_question', CAST(? AS TEXT), ?, ?)",
        user_id,
        action,
        question_id,
        details,
        ts
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

async fn load_question(state: &AppState, tournament_id: i64, id: i64) -> AppResult<Question> {
    bonus::all_questions(&state.db, tournament_id)
        .await?
        .into_iter()
        .find(|q| q.id == id)
        .ok_or(AppError::NotFound)
}

/// Set (or clear) the correct answer of a question.
pub async fn set_answer(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(question_id): Path<i64>,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let t = tournament::current(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let q = load_question(&state, t.id, question_id).await?;
    let answer = if form.get("action").map(String::as_str) == Some("clear") {
        None
    } else {
        let valid: HashSet<i64> = sqlx::query_scalar!(
            r#"SELECT id AS "id!" FROM players WHERE tournament_id = ?"#,
            t.id
        )
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .collect();
        let raw = RawAnswer {
            first: form.get("answer").cloned().unwrap_or_default(),
            second: form.get("answer_b").cloned().unwrap_or_default(),
        };
        match bonus::encode_answer(&q, &raw, &valid) {
            Ok(Some(a)) => Some(a),
            Ok(None) => {
                return page(
                    &state,
                    &user,
                    &csrf,
                    vec!["Vul een antwoord in.".to_owned()],
                    None,
                )
                .await;
            }
            Err(e) => return page(&state, &user, &csrf, vec![e], None).await,
        }
    };
    sqlx::query!(
        "UPDATE bonus_questions SET correct_answer = ? WHERE id = ?",
        answer,
        question_id
    )
    .execute(&state.db)
    .await?;
    audit(
        &state,
        user.id,
        "set_bonus_answer",
        question_id,
        answer.as_deref().unwrap_or("(gewist)"),
    )
    .await?;
    standings::refresh(&state.db, t.id).await?;
    page(
        &state,
        &user,
        &csrf,
        Vec::new(),
        Some("Antwoord opgeslagen; het klassement is bijgewerkt."),
    )
    .await
}

/// Add a round bonus question.
pub async fn create(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let t = tournament::current(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let get = |k: &str| form.get(k).map_or("", |v| v.trim());
    let mut errors = Vec::new();
    let question = get("question");
    if question.is_empty() || question.chars().count() > 200 {
        errors.push("Vul een vraag in van maximaal 200 tekens.".to_owned());
    }
    let round = get("round")
        .parse::<i64>()
        .ok()
        .filter(|r| (1..=7).contains(r));
    if round.is_none() {
        errors.push("Kies een ronde.".to_owned());
    }
    let kind = get("kind");
    if !["player", "number", "yes_no"].contains(&kind) {
        errors.push("Kies een vraagtype.".to_owned());
    }
    let rule = if kind == "number" && get("rule") == "closest" {
        "closest"
    } else {
        "exact"
    };
    let points = get("points")
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|p| p.is_finite() && (0.0..=100.0).contains(p));
    if points.is_none() {
        errors.push("Punten moeten tussen 0 en 100 liggen.".to_owned());
    }
    let closes_at = parse_dutch_local(get("closes_at"));
    if closes_at.is_none() {
        errors.push("Vul een geldige sluitingstijd in.".to_owned());
    }
    let (Some(round), Some(points), Some(closes_at), true) =
        (round, points, closes_at, errors.is_empty())
    else {
        return page(&state, &user, &csrf, errors, None).await;
    };
    let id = sqlx::query_scalar!(
        r#"INSERT INTO bonus_questions (tournament_id, round, question, kind, rule, points, closes_at)
           VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        t.id,
        round,
        question,
        kind,
        rule,
        points,
        closes_at
    )
    .fetch_one(&state.db)
    .await?;
    audit(&state, user.id, "create_bonus_question", id, question).await?;
    page(
        &state,
        &user,
        &csrf,
        Vec::new(),
        Some("Rondebonusvraag toegevoegd."),
    )
    .await
}

/// Delete a round bonus question (and its answers).
pub async fn delete(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(question_id): Path<i64>,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let t = tournament::current(&state.db)
        .await?
        .ok_or(AppError::NotFound)?;
    let q = load_question(&state, t.id, question_id).await?;
    if q.round.is_none() {
        return page(
            &state,
            &user,
            &csrf,
            vec!["De vaste bonusvragen kun je niet verwijderen.".to_owned()],
            None,
        )
        .await;
    }
    sqlx::query!("DELETE FROM bonus_questions WHERE id = ?", question_id)
        .execute(&state.db)
        .await?;
    audit(
        &state,
        user.id,
        "delete_bonus_question",
        question_id,
        &q.question,
    )
    .await?;
    standings::refresh(&state.db, t.id).await?;
    page(&state, &user, &csrf, Vec::new(), Some("Vraag verwijderd.")).await
}
