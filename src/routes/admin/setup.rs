//! Admin: tournament settings and the draw import.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::Response;
use serde::Deserialize;

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::draw::{self, ImportError};
use crate::error::AppResult;
use crate::routes::render;
use crate::state::AppState;
use crate::time_util::{now, parse_dutch_local, to_datetime_local_input};
use crate::tournament::{self, Tournament};

/// Default for a new tournament: first dart of the WK 2026/27,
/// fr 11 Dec 2026 12:30 GMT.
const DEFAULT_START: i64 = 1_796_992_200;

// ---------------------------------------------------------------------------
// Tournament settings
// ---------------------------------------------------------------------------

#[derive(Template)]
#[template(path = "admin/tournament.html")]
struct TournamentPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    exists: bool,
    name: String,
    start_at: String,
    deadline_at: String,
    locked: bool,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

impl<'a> TournamentPage<'a> {
    fn from_tournament(user: &'a User, csrf: &'a str, t: Option<&Tournament>) -> Self {
        Self {
            user: Some(user),
            csrf,
            exists: t.is_some(),
            name: t.map_or_else(|| "PDC WK Darts 2026/27".to_owned(), |t| t.name.clone()),
            start_at: to_datetime_local_input(t.map_or(DEFAULT_START, |t| t.start_at)),
            deadline_at: to_datetime_local_input(t.map_or(DEFAULT_START, |t| t.deadline_at)),
            locked: t.is_some_and(|t| t.locked),
            errors: Vec::new(),
            notice: None,
        }
    }
}

pub async fn tournament_form(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let current = tournament::current(&state.db).await?;
    render(&TournamentPage::from_tournament(
        &user,
        csrf.value(),
        current.as_ref(),
    ))
}

#[derive(Deserialize)]
pub struct TournamentForm {
    csrf: String,
    name: String,
    start_at: String,
    deadline_at: String,
    #[serde(default)]
    locked: Option<String>,
}

pub async fn save_tournament(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<TournamentForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let current = tournament::current(&state.db).await?;

    let name = form.name.trim();
    let start_at = parse_dutch_local(&form.start_at);
    let deadline_at = parse_dutch_local(&form.deadline_at);
    let mut errors = Vec::new();
    if name.is_empty() || name.chars().count() > 80 {
        errors.push("Vul een naam in van maximaal 80 tekens.".to_owned());
    }
    if start_at.is_none() {
        errors.push("Vul een geldige starttijd in.".to_owned());
    }
    if deadline_at.is_none() {
        errors.push("Vul een geldige deadline in.".to_owned());
    }
    let (Some(start_at), Some(deadline_at), true) = (start_at, deadline_at, errors.is_empty())
    else {
        return render(&TournamentPage {
            errors,
            name: name.to_owned(),
            start_at: form.start_at,
            deadline_at: form.deadline_at,
            locked: form.locked.is_some(),
            ..TournamentPage::from_tournament(&user, csrf.value(), current.as_ref())
        });
    };

    let ts = now();
    let notice = match &current {
        None => {
            let id =
                tournament::create_with_defaults(&state.db, name, start_at, deadline_at).await?;
            audit(&state, user.id, "create_tournament", id, name, ts).await?;
            "Toernooi aangemaakt met de standaard puntentelling en bonusvragen."
        }
        Some(t) => {
            let locked = form.locked.is_some();
            let mut tx = state.db.begin().await?;
            sqlx::query!(
                "UPDATE tournaments SET name = ?, start_at = ?, deadline_at = ?, locked = ? WHERE id = ?",
                name,
                start_at,
                deadline_at,
                locked,
                t.id
            )
            .execute(&mut *tx)
            .await?;
            // Pre-tournament bonus questions follow the deadline.
            sqlx::query!(
                "UPDATE bonus_questions SET closes_at = ?
                 WHERE tournament_id = ? AND round IS NULL AND closes_at = ?",
                deadline_at,
                t.id,
                t.deadline_at
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            let details = format!("deadline_at={deadline_at} locked={locked}");
            audit(&state, user.id, "update_tournament", t.id, &details, ts).await?;
            "Toernooi opgeslagen."
        }
    };

    let current = tournament::current(&state.db).await?;
    render(&TournamentPage {
        notice: Some(notice),
        ..TournamentPage::from_tournament(&user, csrf.value(), current.as_ref())
    })
}

async fn audit(
    state: &AppState,
    user_id: i64,
    action: &str,
    tournament_id: i64,
    details: &str,
    ts: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, ?, 'tournament', CAST(? AS TEXT), ?, ?)",
        user_id,
        action,
        tournament_id,
        details,
        ts
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Draw import
// ---------------------------------------------------------------------------

#[derive(Template)]
#[template(path = "admin/import.html")]
struct ImportPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    has_tournament: bool,
    match_count: i64,
    csv: &'a str,
    errors: Vec<String>,
    notice: Option<String>,
}

async fn match_count(state: &AppState, tournament_id: Option<i64>) -> Result<i64, sqlx::Error> {
    let Some(id) = tournament_id else {
        return Ok(0);
    };
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM matches WHERE tournament_id = ? AND round = 1",
        id
    )
    .fetch_one(&state.db)
    .await
}

pub async fn import_form(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let current = tournament::current(&state.db).await?;
    let count = match_count(&state, current.as_ref().map(|t| t.id)).await?;
    render(&ImportPage {
        user: Some(&user),
        csrf: csrf.value(),
        has_tournament: current.is_some(),
        match_count: count,
        csv: "",
        errors: Vec::new(),
        notice: None,
    })
}

#[derive(Deserialize)]
pub struct ImportForm {
    csrf: String,
    csv: String,
    #[serde(default)]
    replace: Option<String>,
}

pub async fn import(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<ImportForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let current = tournament::current(&state.db).await?;
    let mut errors = Vec::new();
    let mut notice = None;
    match &current {
        None => errors.push("Maak eerst een toernooi aan.".to_owned()),
        Some(t) if !t.is_open() => {
            errors.push(
                "De deadline is voorbij; de loting kan niet meer worden gewijzigd.".to_owned(),
            );
        }
        Some(t) => match draw::parse_csv(&form.csv) {
            Err(problems) => errors = problems,
            Ok(parsed) => {
                match draw::import(&state.db, t.id, user.id, &parsed, form.replace.is_some()).await {
                    Ok(()) => {
                        notice = Some(format!(
                            "Loting geïmporteerd: {} partijen, {} spelers. Controleer de categorieën bij Spelers.",
                            parsed.len(),
                            parsed.len() * 2
                        ));
                    }
                    Err(ImportError::AlreadyImported) => errors.push(
                        "Er is al een loting. Vink \"Bestaande loting vervangen\" aan om hem te overschrijven."
                            .to_owned(),
                    ),
                    Err(ImportError::TeamsPicked) => errors.push(
                        "Er zijn al teams gekozen; de loting kan niet meer vervangen worden.".to_owned(),
                    ),
                    Err(ImportError::InvalidDraw) => {
                        errors.push("De loting heeft een ongeldig aantal partijen.".to_owned());
                    }
                    Err(ImportError::Database(err)) => return Err(err.into()),
                }
            }
        },
    }

    let count = match_count(&state, current.as_ref().map(|t| t.id)).await?;
    let keep_csv = if errors.is_empty() {
        ""
    } else {
        form.csv.as_str()
    };
    render(&ImportPage {
        user: Some(&user),
        csrf: csrf.value(),
        has_tournament: current.is_some(),
        match_count: count,
        csv: keep_csv,
        errors,
        notice,
    })
}
