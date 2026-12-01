//! `/team`: pick the darts-manager team and the captain.

use std::collections::HashSet;

use askama::Template;
use axum::extract::State;
use axum::response::Response;
use axum_extra::extract::Form;
use serde::Deserialize;

use super::{format_number, render};
use crate::auth::{CurrentUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::state::AppState;
use crate::team::{self, Pick};
use crate::time_util::{format_dutch, format_dutch_short};
use crate::tournament::{self, CATEGORIES, Scoring, Tournament, category_description};

struct PlayerOption {
    id: i64,
    name: String,
    country: String,
    seed: String,
    picked: bool,
    captain: bool,
}

struct CategoryGroup {
    category: char,
    description: &'static str,
    factor: String,
    picked: usize,
    players: Vec<PlayerOption>,
}

#[derive(Template)]
#[template(path = "team.html")]
struct TeamPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    tournament_name: String,
    /// No tournament or no draw yet.
    unavailable: bool,
    open: bool,
    deadline: String,
    deadline_short: String,
    per_category: usize,
    team_size: usize,
    groups: Vec<CategoryGroup>,
    captain_name: Option<String>,
    submitted_at: Option<String>,
    errors: Vec<String>,
    notice: Option<&'a str>,
}

struct PlayerRow {
    id: i64,
    name: String,
    country: Option<String>,
    seed: Option<i64>,
    category: char,
}

async fn players(state: &AppState, tournament_id: i64) -> Result<Vec<PlayerRow>, sqlx::Error> {
    Ok(sqlx::query!(
        r#"SELECT id AS "id!", name, country, seed, category FROM players
           WHERE tournament_id = ?
           ORDER BY category, seed IS NULL, seed, name"#,
        tournament_id
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| PlayerRow {
        id: r.id,
        name: r.name,
        country: r.country,
        seed: r.seed,
        category: r.category.chars().next().unwrap_or('D'),
    })
    .collect())
}

#[allow(clippy::too_many_arguments)]
fn build_page<'a>(
    user: &'a User,
    csrf: &'a str,
    t: &Tournament,
    scoring: &Scoring,
    all: &[PlayerRow],
    picked: &HashSet<i64>,
    captain: Option<i64>,
    submitted_at: Option<i64>,
) -> TeamPage<'a> {
    let groups = CATEGORIES
        .iter()
        .map(|&category| {
            let players: Vec<PlayerOption> = all
                .iter()
                .filter(|p| p.category == category)
                .map(|p| PlayerOption {
                    id: p.id,
                    name: p.name.clone(),
                    country: p.country.clone().unwrap_or_default(),
                    seed: p.seed.map(|s| s.to_string()).unwrap_or_default(),
                    picked: picked.contains(&p.id),
                    captain: captain == Some(p.id),
                })
                .collect();
            CategoryGroup {
                category,
                description: category_description(category),
                factor: format_number(scoring.get(&format!("team.category_factor.{category}"))),
                picked: players.iter().filter(|p| p.picked).count(),
                players,
            }
        })
        .collect();
    let per_category = scoring.picks_per_category();
    TeamPage {
        user: Some(user),
        csrf,
        tournament_name: t.name.clone(),
        unavailable: all.is_empty(),
        open: t.is_open(),
        deadline: format_dutch(t.deadline_at),
        deadline_short: format_dutch_short(t.deadline_at),
        per_category,
        team_size: per_category * CATEGORIES.len(),
        groups,
        captain_name: captain.and_then(|c| all.iter().find(|p| p.id == c).map(|p| p.name.clone())),
        submitted_at: submitted_at.map(format_dutch),
        errors: Vec::new(),
        notice: None,
    }
}

fn no_tournament<'a>(user: &'a User, csrf: &'a str) -> TeamPage<'a> {
    TeamPage {
        user: Some(user),
        csrf,
        tournament_name: String::new(),
        unavailable: true,
        open: false,
        deadline: String::new(),
        deadline_short: String::new(),
        per_category: 2,
        team_size: 12,
        groups: Vec::new(),
        captain_name: None,
        submitted_at: None,
        errors: Vec::new(),
        notice: None,
    }
}

pub async fn show(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let Some(t) = tournament::current(&state.db).await? else {
        return render(&no_tournament(&user, csrf.value()));
    };
    let scoring = tournament::scoring(&state.db, t.id).await?;
    let all = players(&state, t.id).await?;
    let saved = team::load(&state.db, t.id, user.id).await?;
    let picked = saved.player_ids.iter().copied().collect();
    render(&build_page(
        &user,
        csrf.value(),
        &t,
        &scoring,
        &all,
        &picked,
        saved.captain_id,
        saved.submitted_at,
    ))
}

#[derive(Deserialize)]
pub struct TeamForm {
    csrf: String,
    #[serde(default)]
    player: Vec<i64>,
    #[serde(default)]
    captain: Option<i64>,
}

pub async fn save(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    csrf: CsrfToken,
    Form(form): Form<TeamForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let Some(t) = tournament::current(&state.db).await? else {
        return render(&no_tournament(&user, csrf.value()));
    };
    let scoring = tournament::scoring(&state.db, t.id).await?;
    let all = players(&state, t.id).await?;
    let saved = team::load(&state.db, t.id, user.id).await?;

    if !t.is_open() {
        let picked = saved.player_ids.iter().copied().collect();
        let mut page = build_page(
            &user,
            csrf.value(),
            &t,
            &scoring,
            &all,
            &picked,
            saved.captain_id,
            saved.submitted_at,
        );
        page.errors = vec!["De deadline is voorbij; je team staat vast.".to_owned()];
        return render(&page);
    }

    // Only players of this tournament count; the category comes from the server.
    let picks: Vec<Pick> = form
        .player
        .iter()
        .filter_map(|id| {
            all.iter().find(|p| p.id == *id).map(|p| Pick {
                player_id: p.id,
                category: p.category,
            })
        })
        .collect();
    let mut errors = team::validate(&picks, form.captain, scoring.picks_per_category());
    if picks.len() != form.player.len() {
        errors.insert(0, "Een van de gekozen spelers bestaat niet.".to_owned());
    }

    let picked: HashSet<i64> = picks.iter().map(|p| p.player_id).collect();
    if let (true, Some(captain)) = (errors.is_empty(), form.captain) {
        team::save(&state.db, t.id, user.id, &picks, captain).await?;
        let saved = team::load(&state.db, t.id, user.id).await?;
        let mut page = build_page(
            &user,
            csrf.value(),
            &t,
            &scoring,
            &all,
            &picked,
            saved.captain_id,
            saved.submitted_at,
        );
        page.notice = Some("Je team is opgeslagen. Je kunt het tot de deadline nog aanpassen.");
        return render(&page);
    }

    let mut page = build_page(
        &user,
        csrf.value(),
        &t,
        &scoring,
        &all,
        &picked,
        form.captain,
        saved.submitted_at,
    );
    page.errors = errors;
    render(&page)
}
