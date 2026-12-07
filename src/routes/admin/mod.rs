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
use axum::extract::{Path, State};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use super::render;
use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::{AppError, AppResult};
use crate::invites::{self, NewInvite};
use crate::resets;
use crate::state::AppState;
use crate::time_util::{format_dutch, now};
use crate::tournament;

struct UserRow {
    id: i64,
    name: String,
    email: String,
    is_admin: bool,
    created_at: String,
    has_team: bool,
    predictions: i64,
    /// Last visit (with a cookie or a fresh login), empty when never.
    last_seen: String,
    me: bool,
}

struct InviteRow {
    id: i64,
    note: String,
    uses: i64,
    max_uses: i64,
    grants_admin: bool,
    expires_at: String,
    /// Not usable any more: expired, used up or revoked.
    expired: bool,
    revoked: bool,
}

/// One tile on the admin overview: a number with a short explanation, a
/// link, and a tone (`""`, `"good"`, `"attention"` or `"alarm"`).
struct Tile {
    label: &'static str,
    value: String,
    note: String,
    href: &'static str,
    link: &'static str,
    tone: &'static str,
}

#[derive(Template)]
#[template(path = "admin/overview.html")]
struct OverviewPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    tournament_name: Option<String>,
    attention: Vec<Tile>,
    status: Vec<Tile>,
}

#[derive(Template)]
#[template(path = "admin/participants.html")]
struct ParticipantsPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    users: Vec<UserRow>,
    invites: Vec<InviteRow>,
    new_invite_link: Option<String>,
    /// (name, link) of a freshly made password reset link.
    new_reset_link: Option<(String, String)>,
    notice: Option<String>,
}

async fn load_participants<'a>(
    state: &AppState,
    user: &'a User,
    csrf: &'a CsrfToken,
) -> AppResult<ParticipantsPage<'a>> {
    // What each participant has entered, so the admin can tell which of two
    // double registrations is the one in use.
    let users = sqlx::query!(
        r#"SELECT u.id AS "id!", u.name, u.email, u.is_admin, u.created_at,
                  EXISTS (SELECT 1 FROM teams t WHERE t.user_id = u.id
                          AND t.submitted_at IS NOT NULL) AS "has_team!: bool",
                  (SELECT COUNT(*) FROM predictions p WHERE p.user_id = u.id) AS "predictions!: i64",
                  u.last_seen_at
           FROM users u ORDER BY u.name COLLATE NOCASE, u.created_at"#
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| UserRow {
        me: r.id == user.id,
        id: r.id,
        name: r.name,
        email: r.email,
        is_admin: r.is_admin,
        created_at: format_dutch(r.created_at),
        has_team: r.has_team,
        predictions: r.predictions,
        last_seen: r.last_seen_at.map(format_dutch).unwrap_or_default(),
    })
    .collect();

    let now = now();
    let invites = sqlx::query!(
        r#"SELECT rowid AS "id!: i64", note, uses, max_uses, grants_admin, expires_at, revoked_at
           FROM invites ORDER BY created_at DESC LIMIT 50"#
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| InviteRow {
        id: r.id,
        revoked: r.revoked_at.is_some(),
        note: r.note.unwrap_or_default(),
        uses: r.uses,
        max_uses: r.max_uses,
        grants_admin: r.grants_admin,
        expires_at: format_dutch(r.expires_at),
        expired: r.expires_at <= now || r.uses >= r.max_uses || r.revoked_at.is_some(),
    })
    .collect();

    Ok(ParticipantsPage {
        user: Some(user),
        csrf: csrf.value(),
        users,
        invites,
        new_invite_link: None,
        new_reset_link: None,
        notice: None,
    })
}

async fn load_dashboard(
    state: &AppState,
    user: &User,
    csrf: &CsrfToken,
    new_invite_link: Option<String>,
    new_reset_link: Option<(String, String)>,
) -> AppResult<Response> {
    let mut page = load_participants(state, user, csrf).await?;
    page.new_invite_link = new_invite_link;
    page.new_reset_link = new_reset_link;
    render(&page)
}

pub async fn participants(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    load_dashboard(&state, &user, &csrf, None, None).await
}

fn plural(n: i64, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// `/admin`: what needs doing, then how things stand.
pub async fn dashboard(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let ts = now();
    let mut attention = Vec::new();
    let mut status = Vec::new();
    let Some(t) = tournament::current(&state.db).await? else {
        attention.push(Tile {
            label: "Toernooi",
            value: "Nog niet aangemaakt".to_owned(),
            note: "Begin hier: maak het toernooi aan en laad daarna de loting.".to_owned(),
            href: "/admin/toernooi",
            link: "toernooi aanmaken",
            tone: "alarm",
        });
        return render(&OverviewPage {
            user: Some(&user),
            csrf: csrf.value(),
            tournament_name: None,
            attention,
            status,
        });
    };

    let c = sqlx::query!(
        r#"SELECT
             (SELECT COUNT(*) FROM players WHERE tournament_id = ?1) AS "players!: i64",
             (SELECT COUNT(*) FROM users) AS "users!: i64",
             (SELECT COUNT(*) FROM teams WHERE tournament_id = ?1
                AND submitted_at IS NOT NULL AND captain_id IS NOT NULL) AS "teams!: i64",
             (SELECT COUNT(*) FROM matches WHERE tournament_id = ?1
                AND player1_id IS NOT NULL AND player2_id IS NOT NULL
                AND start_at IS NULL AND status != 'finished') AS "unscheduled!: i64",
             (SELECT COUNT(*) FROM matches WHERE tournament_id = ?1
                AND player1_id IS NOT NULL AND player2_id IS NOT NULL
                AND start_at < ?2 - 3 * 3600 AND status != 'finished') AS "overdue!: i64",
             (SELECT COUNT(*) FROM matches WHERE tournament_id = ?1
                AND status = 'finished') AS "finished!: i64",
             (SELECT COUNT(*) FROM matches WHERE tournament_id = ?1) AS "matches!: i64",
             (SELECT COUNT(*) FROM invites WHERE revoked_at IS NULL
                AND expires_at > ?2 AND uses < max_uses) AS "invites!: i64",
             (SELECT COUNT(*) FROM sync_log WHERE level != 'info'
                AND created_at > ?2 - 86400) AS "warnings!: i64""#,
        t.id,
        ts
    )
    .fetch_one(&state.db)
    .await?;

    // Deadline
    let open = t.is_open();
    let hours_left = (t.deadline_at - ts) / 3600;
    status.push(Tile {
        label: "Deadline teams en bonus",
        value: if open {
            if hours_left >= 48 {
                plural(hours_left / 24, "dag", "dagen")
            } else {
                plural(hours_left.max(0), "uur", "uur")
            }
        } else {
            "Op slot".to_owned()
        },
        note: format_dutch(t.deadline_at),
        href: "/admin/toernooi",
        link: "toernooi",
        tone: if open && hours_left < 48 {
            "attention"
        } else {
            ""
        },
    });

    if c.players == 0 {
        attention.push(Tile {
            label: "Loting",
            value: "Nog niet geladen".to_owned(),
            note: "Zonder loting kan niemand een team kiezen.".to_owned(),
            href: "/admin/import",
            link: "loting laden",
            tone: "alarm",
        });
    }
    let missing = c.users - c.teams;
    let teams_tile = Tile {
        label: "Teams ingediend",
        value: format!("{} van {}", c.teams, c.users),
        note: if missing > 0 && open {
            format!(
                "{} nog zonder team",
                plural(missing, "deelnemer", "deelnemers")
            )
        } else {
            "deelnemers".to_owned()
        },
        href: "/admin/deelnemers",
        link: "deelnemers",
        tone: if missing > 0 && open && hours_left < 48 {
            "attention"
        } else if missing == 0 && c.users > 0 {
            "good"
        } else {
            ""
        },
    };
    if teams_tile.tone == "attention" {
        attention.push(teams_tile);
    } else {
        status.push(teams_tile);
    }
    if c.unscheduled > 0 && c.players > 0 {
        attention.push(Tile {
            label: "Zonder starttijd",
            value: plural(c.unscheduled, "partij", "partijen"),
            note: "Gaan pas op slot als er een starttijd is; de sync vult ze aan zodra de bron ze heeft."
                .to_owned(),
            href: "/admin/uitslagen",
            link: "uitslagen en tijden",
            tone: if t.start_at - ts < 2 * 86400 {
                "alarm"
            } else {
                "attention"
            },
        });
    }
    if c.overdue > 0 {
        attention.push(Tile {
            label: "Uitslag ontbreekt",
            value: plural(c.overdue, "partij", "partijen"),
            note: "Meer dan 3 uur geleden begonnen, nog geen uitslag.".to_owned(),
            href: "/admin/uitslagen",
            link: "uitslagen invoeren",
            tone: "alarm",
        });
    }
    let stopped = crate::sync::state_get(&state.db, "stopped").await?;
    if stopped.is_some() {
        attention.push(Tile {
            label: "Automatische uitslagen",
            value: "Staan stil".to_owned(),
            note: "De bron weigert de sleutel. Voer uitslagen zelf in.".to_owned(),
            href: "/admin/sync",
            link: "bekijken",
            tone: "alarm",
        });
    }
    if c.warnings > 0 {
        attention.push(Tile {
            label: "Meldingen van de sync",
            value: c.warnings.to_string(),
            note: "in de afgelopen 24 uur".to_owned(),
            href: "/admin/sync",
            link: "bekijken",
            tone: "attention",
        });
    }

    status.push(Tile {
        label: "Uitslagen",
        value: format!("{} van {}", c.finished, c.matches),
        note: "partijen gespeeld".to_owned(),
        href: "/admin/uitslagen",
        link: "uitslagen",
        tone: "",
    });
    let remaining = crate::sync::state_get(&state.db, "remaining").await?;
    let last_run = crate::sync::state_get(&state.db, "last_run")
        .await?
        .and_then(|v| v.parse::<i64>().ok());
    status.push(Tile {
        label: "Automatische uitslagen",
        value: if state.sync.is_some() && stopped.is_some() {
            "Staat stil".to_owned()
        } else if state.sync.is_some() {
            "Aan".to_owned()
        } else {
            "Uit".to_owned()
        },
        note: match (state.sync.is_some(), last_run) {
            (false, _) => "Geen API-sleutel; je voert uitslagen zelf in.".to_owned(),
            (true, None) => "Nog niet gedraaid.".to_owned(),
            (true, Some(at)) => match remaining {
                Some(left) => format!("Laatst {} · {left} verzoeken over", format_dutch(at)),
                None => format!("Laatst {}", format_dutch(at)),
            },
        },
        href: "/admin/sync",
        link: "sync",
        tone: match (state.sync.is_some(), stopped.is_some()) {
            (true, false) => "good",
            (true, true) => "alarm",
            _ => "",
        },
    });
    status.push(Tile {
        label: "Open uitnodigingen",
        value: c.invites.to_string(),
        note: "links die nog werken".to_owned(),
        href: "/admin/deelnemers",
        link: "uitnodigen",
        tone: "",
    });

    render(&OverviewPage {
        user: Some(&user),
        csrf: csrf.value(),
        tournament_name: Some(t.name),
        attention,
        status,
    })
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
    load_dashboard(&state, &user, &csrf, Some(link), None).await
}

#[derive(Deserialize)]
pub struct RevokeForm {
    csrf: String,
}

/// Revoke an invite link: it stops working at once. Accounts already made
/// with it stay.
pub async fn revoke_invite(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(id): Path<i64>,
    Form(form): Form<RevokeForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    if !invites::revoke(&state.db, id, user.id).await? {
        return Err(AppError::NotFound);
    }
    tracing::info!(invite = id, by = user.id, "invite revoked");
    Ok(axum::response::Redirect::to("/admin/deelnemers").into_response())
}

#[derive(Deserialize)]
pub struct DeleteUserForm {
    csrf: String,
}

/// Delete a participant (e.g. a double registration) with all their entries.
pub async fn delete_user(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(id): Path<i64>,
    Form(form): Form<DeleteUserForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    match crate::auth::delete_user(&state.db, id, user.id).await {
        Ok(name) => {
            tracing::info!(user_id = id, by = user.id, "participant deleted");
            if let Some(t) = tournament::current(&state.db).await? {
                crate::standings::refresh(&state.db, t.id).await?;
            }
            let mut page = load_participants(&state, &user, &csrf).await?;
            page.notice = Some(format!(
                "{name} is verwijderd, met team, voorspellingen en bonusantwoorden."
            ));
            render(&page)
        }
        Err(crate::auth::DeleteUserError::NotFound) => Err(AppError::NotFound),
        Err(crate::auth::DeleteUserError::OwnAccount) => Err(AppError::BadRequest(
            "Je kunt je eigen account niet verwijderen.".to_owned(),
        )),
        Err(crate::auth::DeleteUserError::Database(e)) => Err(e.into()),
    }
}

#[derive(Deserialize)]
pub struct ResetLinkForm {
    csrf: String,
}

/// Make a one-time password reset link for a participant.
pub async fn reset_link(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
    Path(id): Path<i64>,
    Form(form): Form<ResetLinkForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let Some(token) = resets::create(&state.db, id, user.id).await? else {
        return Err(AppError::NotFound);
    };
    let name = sqlx::query_scalar!("SELECT name FROM users WHERE id = ?", id)
        .fetch_one(&state.db)
        .await?;
    tracing::info!(user_id = id, by = user.id, "password reset link created");
    let link = format!("{}/wachtwoord/{}", state.config.public_url, token);
    load_dashboard(&state, &user, &csrf, None, Some((name, link))).await
}
