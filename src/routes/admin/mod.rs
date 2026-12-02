//! Admin area. Reachable only from the admin network and for `is_admin` users.

pub mod bonus;
pub mod export;
pub mod logins;
pub mod players;
pub mod results;
pub mod scoring;
pub mod setup;
pub mod sync;

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::Response;
use serde::Deserialize;

use super::render;
use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::{AppError, AppResult};
use crate::invites::{self, NewInvite};
use crate::state::AppState;
use crate::time_util::{format_dutch, now};
use crate::tournament;

struct UserRow {
    name: String,
    email: String,
    is_admin: bool,
    created_at: String,
}

struct InviteRow {
    note: String,
    uses: i64,
    max_uses: i64,
    grants_admin: bool,
    expires_at: String,
    expired: bool,
}

struct TournamentSummary {
    name: String,
    deadline: String,
    open: bool,
    players: i64,
    teams: i64,
}

#[derive(Template)]
#[template(path = "admin/dashboard.html")]
struct DashboardPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    tournament: Option<TournamentSummary>,
    users: Vec<UserRow>,
    invites: Vec<InviteRow>,
    new_invite_link: Option<String>,
}

async fn load_dashboard(
    state: &AppState,
    user: &User,
    csrf: &CsrfToken,
    new_invite_link: Option<String>,
) -> AppResult<Response> {
    let users = sqlx::query!("SELECT name, email, is_admin, created_at FROM users ORDER BY name")
        .fetch_all(&state.db)
        .await?
        .into_iter()
        .map(|r| UserRow {
            name: r.name,
            email: r.email,
            is_admin: r.is_admin,
            created_at: format_dutch(r.created_at),
        })
        .collect();

    let now = now();
    let invites = sqlx::query!(
        "SELECT note, uses, max_uses, grants_admin, expires_at FROM invites ORDER BY created_at DESC LIMIT 50"
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| InviteRow {
        note: r.note.unwrap_or_default(),
        uses: r.uses,
        max_uses: r.max_uses,
        grants_admin: r.grants_admin,
        expires_at: format_dutch(r.expires_at),
        expired: r.expires_at <= now || r.uses >= r.max_uses,
    })
    .collect();

    let tournament = match tournament::current(&state.db).await? {
        Some(t) => {
            let players =
                sqlx::query_scalar!("SELECT COUNT(*) FROM players WHERE tournament_id = ?", t.id)
                    .fetch_one(&state.db)
                    .await?;
            let teams = sqlx::query_scalar!(
                "SELECT COUNT(*) FROM teams WHERE tournament_id = ? AND submitted_at IS NOT NULL",
                t.id
            )
            .fetch_one(&state.db)
            .await?;
            Some(TournamentSummary {
                open: t.is_open(),
                deadline: format_dutch(t.deadline_at),
                name: t.name,
                players,
                teams,
            })
        }
        None => None,
    };

    render(&DashboardPage {
        user: Some(user),
        csrf: csrf.value(),
        tournament,
        users,
        invites,
        new_invite_link,
    })
}

pub async fn dashboard(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    load_dashboard(&state, &user, &csrf, None).await
}

#[derive(Deserialize)]
pub struct InviteForm {
    csrf: String,
    max_uses: i64,
    valid_days: i64,
    #[serde(default)]
    note: String,
    #[serde(default)]
    grants_admin: Option<String>,
}

pub async fn create_invite(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<InviteForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    if !(1..=500).contains(&form.max_uses) || !(1..=60).contains(&form.valid_days) {
        return Err(AppError::BadRequest(
            "Aantal keer bruikbaar moet tussen 1 en 500 liggen, geldigheid tussen 1 en 60 dagen."
                .to_owned(),
        ));
    }
    let note = form.note.trim();
    let token = invites::create(
        &state.db,
        NewInvite {
            created_by: Some(user.id),
            max_uses: form.max_uses,
            valid_days: form.valid_days,
            grants_admin: form.grants_admin.is_some(),
            note: (!note.is_empty()).then(|| note.chars().take(100).collect()),
        },
    )
    .await?;
    let link = format!("{}/invite/{}", state.config.public_url, token);
    load_dashboard(&state, &user, &csrf, Some(link)).await
}
