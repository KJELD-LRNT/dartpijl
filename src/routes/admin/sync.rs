//! Admin: status of the automatic results and a "sync now" button.

use askama::Template;
use axum::Form;
use axum::extract::State;
use axum::response::Response;
use serde::Deserialize;

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::routes::render;
use crate::state::AppState;
use crate::time_util::format_dutch;
use crate::{sync, tasks, tournament};

struct LogRow {
    at: String,
    level: String,
    message: String,
}

#[derive(Template)]
#[template(path = "admin/sync.html")]
struct SyncPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    enabled: bool,
    interval: u64,
    last_run: String,
    /// Calls left, when the provider says so (TheSportsDB mostly doesn't).
    remaining: Option<String>,
    linked: i64,
    players: i64,
    synced_results: i64,
    /// Since when the provider refuses the key, if it does.
    stopped: Option<String>,
    log: Vec<LogRow>,
    notice: Option<String>,
}

async fn page(
    state: &AppState,
    user: &User,
    csrf: &CsrfToken,
    notice: Option<String>,
) -> AppResult<Response> {
    let (linked, players, synced_results) = match tournament::current(&state.db).await? {
        Some(t) => {
            let r = sqlx::query!(
                r#"SELECT COUNT(external_id) AS "linked!: i64", COUNT(*) AS "total!: i64"
                   FROM players WHERE tournament_id = ?"#,
                t.id
            )
            .fetch_one(&state.db)
            .await?;
            let synced = sqlx::query_scalar!(
                "SELECT COUNT(*) FROM matches WHERE tournament_id = ? AND result_source = 'sync'",
                t.id
            )
            .fetch_one(&state.db)
            .await?;
            (r.linked, r.total, synced)
        }
        None => (0, 0, 0),
    };
    let last_run = sync::state_get(&state.db, "last_run")
        .await?
        .and_then(|v| v.parse::<i64>().ok())
        .map_or_else(|| "nog niet".to_owned(), format_dutch);
    let limit = sync::state_get(&state.db, "limit").await?;
    let remaining = match (sync::state_get(&state.db, "remaining").await?, limit) {
        (Some(left), Some(limit)) => Some(format!("{left} van {limit}")),
        (Some(left), None) => Some(left),
        (None, _) => None,
    };
    let stopped = sync::state_get(&state.db, "stopped")
        .await?
        .and_then(|v| v.parse::<i64>().ok())
        .map(format_dutch);
    let log =
        sqlx::query!("SELECT created_at, level, message FROM sync_log ORDER BY id DESC LIMIT 30")
            .fetch_all(&state.db)
            .await?
            .into_iter()
            .map(|r| LogRow {
                at: format_dutch(r.created_at),
                level: r.level,
                message: r.message,
            })
            .collect();
    render(&SyncPage {
        user: Some(user),
        csrf: csrf.value(),
        enabled: state.sync.is_some(),
        interval: state.config.sync_interval_minutes.max(5),
        last_run,
        remaining,
        linked,
        players,
        synced_results,
        stopped,
        log,
        notice,
    })
}

pub async fn show(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    page(&state, &user, &csrf, None).await
}

#[derive(Deserialize)]
pub struct RunForm {
    csrf: String,
}

pub async fn run(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Form(form): Form<RunForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let summary = tasks::run_sync(&state, true).await;
    page(&state, &user, &csrf, Some(summary)).await
}
