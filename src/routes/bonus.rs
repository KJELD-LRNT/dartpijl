//! `/bonus`: the pre-tournament bonus questions.

use std::collections::{HashMap, HashSet};

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::Response;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::bonus::{self, Question, RawAnswer};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::state::AppState;
use crate::time_util::{format_dutch, now};
use crate::tournament;

struct PlayerChoice {
    id: String,
    label: String,
}

struct QuestionView {
    /// "Vooraf" or "Rondebonus · Ronde 2"; a heading is shown at each change.
    group: String,
    group_start: bool,
    id: i64,
    question: String,
    kind: String,
    points: String,
    open: bool,
    closes_at: String,
    first: String,
    second: String,
    /// Human-readable answer for closed questions.
    answer_text: String,
    min: i64,
    max: i64,
}

#[derive(Template)]
#[template(path = "bonus.html")]
struct BonusPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    unavailable: bool,
    has_players: bool,
    any_open: bool,
    questions: Vec<QuestionView>,
    players: Vec<PlayerChoice>,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

fn points_text(q: &Question) -> String {
    let points = format_number(q.points);
    match (q.rule.as_str(), q.points_near, q.margin) {
        (_, _, _) if q.points == 0.0 => "telt als tiebreaker".to_owned(),
        ("closest", Some(near), Some(margin)) => format!(
            "{points} punten voor het dichtstbij, {} binnen {margin}",
            format_number(near)
        ),
        ("closest", _, _) => format!("{points} punten voor het dichtstbij"),
        (_, _, _) if q.kind == "two_players" => format!("{points} punten per juiste speler"),
        _ => format!("{points} punten"),
    }
}

fn answer_text(kind: &str, answer: &str, names: &HashMap<i64, String>) -> String {
    let name = |id: &str| {
        id.parse::<i64>()
            .ok()
            .and_then(|id| names.get(&id).cloned())
            .unwrap_or_else(|| "?".to_owned())
    };
    match kind {
        "player" => name(answer),
        "two_players" => answer.split(',').map(name).collect::<Vec<_>>().join(" en "),
        "yes_no" if answer == "yes" => "Ja".to_owned(),
        "yes_no" => "Nee".to_owned(),
        _ => answer.to_owned(),
    }
}

async fn build_page<'a>(
    state: &AppState,
    user: &'a User,
    csrf: &'a str,
    submitted: Option<&HashMap<String, String>>,
) -> AppResult<BonusPage<'a>> {
    let mut page = BonusPage {
        user: Some(user),
        csrf,
        unavailable: true,
        has_players: false,
        any_open: false,
        questions: Vec::new(),
        players: Vec::new(),
        errors: Vec::new(),
        notice: None,
    };
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(page);
    };
    let questions = bonus::all_questions(&state.db, t.id).await?;
    let saved = bonus::answers(&state.db, t.id, user.id).await?;
    let players = sqlx::query!(
        r#"SELECT id AS "id!", name, seed FROM players WHERE tournament_id = ? ORDER BY name"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?;
    let names: HashMap<i64, String> = players.iter().map(|p| (p.id, p.name.clone())).collect();
    page.players = players
        .into_iter()
        .map(|p| PlayerChoice {
            id: p.id.to_string(),
            label: match p.seed {
                Some(seed) => format!("{} ({seed})", p.name),
                None => p.name,
            },
        })
        .collect();
    page.has_players = !page.players.is_empty();

    let now = now();
    page.questions = questions
        .iter()
        .map(|q| {
            let open = q.is_open_at(now, t.is_open_at(now));
            let stored = saved.get(&q.id).cloned().unwrap_or_default();
            let (first, second) = match submitted {
                Some(form) if open => (
                    form.get(&format!("q{}", q.id)).cloned().unwrap_or_default(),
                    form.get(&format!("q{}_b", q.id))
                        .cloned()
                        .unwrap_or_default(),
                ),
                _ => match stored.split_once(',') {
                    Some((a, b)) if q.kind == "two_players" => (a.to_owned(), b.to_owned()),
                    _ => (stored.clone(), String::new()),
                },
            };
            let (min, max) = if q.code.as_deref() == Some("highest_finish") {
                (2, 170)
            } else {
                (0, 100_000)
            };
            QuestionView {
                group: q.round.map_or_else(
                    || "Vooraf".to_owned(),
                    |r| format!("Rondebonus · {}", crate::draw::round_name(r)),
                ),
                group_start: false,
                id: q.id,
                question: q.question.clone(),
                kind: q.kind.clone(),
                points: points_text(q),
                open,
                closes_at: format_dutch(q.closes_at),
                answer_text: if stored.is_empty() {
                    "geen antwoord".to_owned()
                } else {
                    answer_text(&q.kind, &stored, &names)
                },
                first,
                second,
                min,
                max,
            }
        })
        .collect();
    let mut previous = String::new();
    for q in &mut page.questions {
        q.group_start = q.group != previous;
        previous.clone_from(&q.group);
    }
    page.any_open = page.questions.iter().any(|q| q.open);
    page.unavailable = page.questions.is_empty();
    Ok(page)
}

pub async fn show(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    render(&build_page(&state, &user, csrf.value(), None).await?)
}

pub async fn save(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let Some(t) = tournament::current(&state.db).await? else {
        return render(&build_page(&state, &user, csrf.value(), None).await?);
    };
    let questions = bonus::all_questions(&state.db, t.id).await?;
    let valid_players: HashSet<i64> = sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM players WHERE tournament_id = ?"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .collect();

    let now = now();
    let mut answers = Vec::new();
    let mut errors = Vec::new();
    let mut skipped_closed = false;
    for q in &questions {
        let key = format!("q{}", q.id);
        if !form.contains_key(&key) {
            continue;
        }
        // Closed questions are never changed, whatever the form says.
        if !q.is_open_at(now, t.is_open_at(now)) {
            skipped_closed = true;
            continue;
        }
        let raw = RawAnswer {
            first: form.get(&key).cloned().unwrap_or_default(),
            second: form
                .get(&format!("q{}_b", q.id))
                .cloned()
                .unwrap_or_default(),
        };
        match bonus::encode_answer(q, &raw, &valid_players) {
            Ok(answer) => answers.push((q.id, answer)),
            Err(message) => errors.push(message),
        }
    }

    if errors.is_empty() {
        bonus::save(&state.db, user.id, &answers).await?;
        let mut page = build_page(&state, &user, csrf.value(), None).await?;
        if skipped_closed {
            page.errors =
                vec!["Sommige vragen waren al gesloten en zijn niet gewijzigd.".to_owned()];
        }
        page.notice = Some("Je antwoorden zijn opgeslagen.");
        return render(&page);
    }
    let mut page = build_page(&state, &user, csrf.value(), Some(&form)).await?;
    page.errors = errors;
    render(&page)
}
