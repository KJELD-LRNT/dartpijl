//! Admin: review players and adjust their category before the deadline.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::{AppError, AppResult};
use crate::routes::render;
use crate::state::AppState;
use crate::time_util::now;
use crate::tournament::{self, CATEGORIES};

struct PlayerRow {
    id: i64,
    name: String,
    country: String,
    seed: String,
    category: String,
    picked_by: i64,
}

struct CategoryCount {
    category: char,
    count: usize,
}

#[derive(Template)]
#[template(path = "admin/players.html")]
struct PlayersPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    open: bool,
    players: Vec<PlayerRow>,
    counts: Vec<CategoryCount>,
    categories: [char; 6],
}

pub async fn list(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let Some(t) = tournament::current(&state.db).await? else {
        return Ok(Redirect::to("/admin/toernooi").into_response());
    };
    let players: Vec<PlayerRow> = sqlx::query!(
        r#"SELECT p.id AS "id!", p.name, p.country, p.seed, p.category,
                  (SELECT COUNT(*) FROM team_picks tp WHERE tp.player_id = p.id) AS "picked_by!: i64"
           FROM players p WHERE p.tournament_id = ?
           ORDER BY p.category, p.seed IS NULL, p.seed, p.name"#,
        t.id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| PlayerRow {
        id: r.id,
        name: r.name,
        country: r.country.unwrap_or_default(),
        seed: r.seed.map(|s| s.to_string()).unwrap_or_default(),
        category: r.category,
        picked_by: r.picked_by,
    })
    .collect();
    let counts = CATEGORIES
        .iter()
        .map(|&category| CategoryCount {
            category,
            count: players
                .iter()
                .filter(|p| p.category.starts_with(category))
                .count(),
        })
        .collect();
    render(&PlayersPage {
        user: Some(&user),
        csrf: csrf.value(),
        open: t.is_open(),
        players,
        counts,
        categories: CATEGORIES,
    })
}

#[derive(Deserialize)]
pub struct PlayerForm {
    csrf: String,
    name: String,
    #[serde(default)]
    country: String,
    category: String,
}

pub async fn update(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(player_id): Path<i64>,
    Form(form): Form<PlayerForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let Some(t) = tournament::current(&state.db).await? else {
        return Err(AppError::NotFound);
    };
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::BadRequest(
            "Vul een spelernaam in van maximaal 60 tekens.".to_owned(),
        ));
    }
    let category = form.category.trim().to_ascii_uppercase();
    if !CATEGORIES.iter().any(|c| category == c.to_string()) {
        return Err(AppError::BadRequest("Onbekende categorie.".to_owned()));
    }
    let current = sqlx::query_scalar!(
        "SELECT category FROM players WHERE id = ? AND tournament_id = ?",
        player_id,
        t.id
    )
    .fetch_optional(&state.db)
    .await?
    .ok_or(AppError::NotFound)?;
    if current != category && !t.is_open() {
        return Err(AppError::BadRequest(
            "De deadline is voorbij; categorieën liggen vast.".to_owned(),
        ));
    }
    let country = form.country.trim();
    let country = (!country.is_empty()).then(|| country.chars().take(40).collect::<String>());
    sqlx::query!(
        "UPDATE players SET name = ?, country = ?, category = ? WHERE id = ?",
        name,
        country,
        category,
        player_id
    )
    .execute(&state.db)
    .await?;
    let ts = now();
    let details = format!("name={name} category={category}");
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, 'update_player', 'player', CAST(? AS TEXT), ?, ?)",
        user.id,
        player_id,
        details,
        ts
    )
    .execute(&state.db)
    .await?;
    Ok(Redirect::to(&format!("/admin/spelers#speler-{player_id}")).into_response())
}
