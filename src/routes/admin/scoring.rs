//! Admin: the scoring table, editable until the deadline.

use std::collections::HashMap;

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect, Response};

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::routes::{format_number, render};
use crate::state::AppState;
use crate::time_util::now;
use crate::tournament::{self, SCORING_DEFAULTS};

struct ScoringRow {
    key: &'static str,
    label: &'static str,
    value: String,
    default: String,
}

struct BonusRow {
    question: String,
    points: String,
}

#[derive(Template)]
#[template(path = "admin/scoring.html")]
struct ScoringPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    open: bool,
    rows: Vec<ScoringRow>,
    bonus: Vec<BonusRow>,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

fn parse_number(text: &str) -> Option<f64> {
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && (0.0..=1000.0).contains(v))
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
    let scoring = tournament::scoring(&state.db, t.id).await?;
    let rows = SCORING_DEFAULTS
        .iter()
        .map(|d| ScoringRow {
            key: d.key,
            label: d.label,
            value: format_number(scoring.get(d.key)),
            default: format_number(d.value),
        })
        .collect();
    let bonus = crate::bonus::pre_tournament_questions(&state.db, t.id)
        .await?
        .into_iter()
        .map(|q| BonusRow {
            points: match (q.points_near, q.margin) {
                (Some(near), Some(margin)) => format!(
                    "{} (dichtstbij) / {} (binnen {margin})",
                    format_number(q.points),
                    format_number(near)
                ),
                _ => format_number(q.points),
            },
            question: q.question,
        })
        .collect();
    render(&ScoringPage {
        user: Some(user),
        csrf: csrf.value(),
        open: t.is_open(),
        rows,
        bonus,
        errors,
        notice,
    })
}

pub async fn form(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    page(&state, &user, &csrf, Vec::new(), None).await
}

pub async fn save(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<HashMap<String, String>>,
) -> AppResult<Response> {
    csrf.verify(form.get("csrf").map_or("", String::as_str))?;
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(Redirect::to("/admin/toernooi").into_response());
    };
    if !t.is_open() {
        let errors = vec!["De deadline is voorbij; de puntentelling ligt vast.".to_owned()];
        return page(&state, &user, &csrf, errors, None).await;
    }

    let mut values = Vec::new();
    let mut errors = Vec::new();
    for d in SCORING_DEFAULTS {
        let raw = form.get(d.key).map_or("", String::as_str);
        match parse_number(raw) {
            Some(v) if d.key == "team.picks_per_category" && (v.fract() != 0.0 || v < 1.0) => {
                errors.push(format!(
                    "{}: vul een heel getal van minimaal 1 in.",
                    d.label
                ));
            }
            Some(v) => values.push((d.key, v)),
            None => errors.push(format!("{}: vul een getal tussen 0 en 1000 in.", d.label)),
        }
    }
    if !errors.is_empty() {
        return page(&state, &user, &csrf, errors, None).await;
    }

    let ts = now();
    let mut tx = state.db.begin().await?;
    for (key, value) in &values {
        sqlx::query!(
            "INSERT INTO scoring (tournament_id, key, value) VALUES (?, ?, ?)
             ON CONFLICT (tournament_id, key) DO UPDATE SET value = excluded.value",
            t.id,
            key,
            value
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at)
         VALUES (?, 'update_scoring', 'tournament', CAST(? AS TEXT), ?)",
        user.id,
        t.id,
        ts
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    crate::standings::refresh(&state.db, t.id).await?;
    page(
        &state,
        &user,
        &csrf,
        Vec::new(),
        Some("Puntentelling opgeslagen."),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dutch_decimals() {
        assert_eq!(format_number(2.0), "2");
        assert_eq!(format_number(1.25), "1,25");
        assert_eq!(parse_number("1,5"), Some(1.5));
        assert_eq!(parse_number(" 3 "), Some(3.0));
        assert_eq!(parse_number("-1"), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number(""), None);
    }
}
