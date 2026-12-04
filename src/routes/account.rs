//! Login, logout, registration through an invite link and password reset
//! through a link from the admin.

use askama::Template;
use axum::Form;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;

use super::render;
use crate::auth::{
    MIN_PASSWORD_LEN, MaybeUser, User, burn_password_check, end_session, removal_cookie,
    start_session, verify_password,
};
use crate::csrf::CsrfToken;
use crate::error::{AppError, AppResult};
use crate::invites::{self, InviteStatus, RedeemError, Registration};
use crate::net::ClientIp;
use crate::resets::{self, ResetError};
use crate::state::AppState;
use crate::time_util;
use axum::http::StatusCode;
use std::net::IpAddr;

// ---------------------------------------------------------------------------
// Login
// ---------------------------------------------------------------------------

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    email: &'a str,
    error: Option<&'a str>,
}

#[derive(Deserialize)]
pub struct LoginQuery {
    /// Prefill, from the registration page when the address already exists.
    #[serde(default)]
    email: Option<String>,
}

pub async fn login_form(
    MaybeUser(user): MaybeUser,
    csrf: CsrfToken,
    Query(query): Query<LoginQuery>,
) -> AppResult<Response> {
    if user.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    let email = query.email.as_deref().unwrap_or("").trim();
    render(&LoginPage {
        user: None,
        csrf: csrf.value(),
        email: if email.len() <= 254 { email } else { "" },
        error: None,
    })
}

#[derive(Deserialize)]
pub struct LoginForm {
    csrf: String,
    email: String,
    password: String,
    /// "Ingelogd blijven": a 30-day cookie instead of one for this browser session.
    #[serde(default)]
    remember: Option<String>,
}

pub async fn login(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    ClientIp(ip): ClientIp,
    Form(form): Form<LoginForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let email = form.email.trim();
    let now = time_util::now();
    let guard = &state.login_guard;

    if let Err(blocked) = guard.check(email, ip, now) {
        tracing::warn!(%ip, account = email, "login blocked after too many failures");
        log_attempt(&state, now, email, None, ip, "blocked").await?;
        let minutes = blocked.minutes_left(now);
        let message = format!(
            "Te veel mislukte inlogpogingen. Probeer het over {minutes} {} opnieuw.",
            if minutes == 1 { "minuut" } else { "minuten" }
        );
        let mut response = render(&LoginPage {
            user: None,
            csrf: csrf.value(),
            email,
            error: Some(&message),
        })?;
        *response.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        return Ok(response);
    }

    let row = sqlx::query!(
        r#"SELECT id AS "id!", password_hash FROM users WHERE email = ? COLLATE NOCASE"#,
        email
    )
    .fetch_optional(&state.db)
    .await?;

    let known_id = row.as_ref().map(|row| row.id);
    let user_id = match row {
        Some(row) => verify_password(&form.password, &row.password_hash).then_some(row.id),
        None => {
            burn_password_check(&form.password);
            None
        }
    };
    let Some(user_id) = user_id else {
        guard.failure(email, ip, now);
        // fail2ban/CrowdSec on the proxy can match this line.
        tracing::warn!(%ip, account = email, "failed login");
        log_attempt(&state, now, email, known_id, ip, "failed").await?;
        return render(&LoginPage {
            user: None,
            csrf: csrf.value(),
            email,
            error: Some("Onbekende combinatie van e-mailadres en wachtwoord."),
        });
    };

    guard.success(email);
    log_attempt(&state, now, email, Some(user_id), ip, "ok").await?;
    let cookie = start_session(&state, user_id, form.remember.is_some()).await?;
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}

async fn log_attempt(
    state: &AppState,
    now: i64,
    email: &str,
    user_id: Option<i64>,
    ip: IpAddr,
    outcome: &str,
) -> AppResult<()> {
    let ip = ip.to_string();
    // Cap what a stranger can make us store.
    let email: String = email.chars().take(200).collect();
    sqlx::query!(
        "INSERT INTO login_log (created_at, email, user_id, ip, outcome) VALUES (?, ?, ?, ?, ?)",
        now,
        email,
        user_id,
        ip,
        outcome
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct LogoutForm {
    csrf: String,
}

pub async fn logout(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    Form(form): Form<LogoutForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    end_session(&state.db, &jar).await?;
    Ok((jar.remove(removal_cookie()), Redirect::to("/login")).into_response())
}

// ---------------------------------------------------------------------------
// Registration via invite
// ---------------------------------------------------------------------------

#[derive(Template)]
#[template(path = "register.html")]
struct RegisterPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    token: &'a str,
    valid: bool,
    /// Why the invite can't be used, when `valid` is false.
    invalid_reason: &'a str,
    name: &'a str,
    email: &'a str,
    error: Option<&'a str>,
    /// The e-mail address already has an account: offer the login page.
    email_taken: bool,
    min_password_len: usize,
}

pub async fn register_form(
    State(state): State<AppState>,
    csrf: CsrfToken,
    Path(token): Path<String>,
) -> AppResult<Response> {
    let status = invites::status(&state.db, &token).await?;
    render(&RegisterPage {
        user: None,
        csrf: csrf.value(),
        token: &token,
        valid: status == InviteStatus::Valid,
        invalid_reason: status.message(),
        name: "",
        email: "",
        error: None,
        email_taken: false,
        min_password_len: MIN_PASSWORD_LEN,
    })
}

#[derive(Deserialize)]
pub struct RegisterForm {
    csrf: String,
    name: String,
    email: String,
    password: String,
    password_confirm: String,
}

fn validate_registration(form: &RegisterForm) -> Result<(), &'static str> {
    crate::users::validate(&form.name, &form.email, &form.password)?;
    if form.password != form.password_confirm {
        return Err("De wachtwoorden komen niet overeen.");
    }
    Ok(())
}

pub async fn register(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    ClientIp(ip): ClientIp,
    Path(token): Path<String>,
    Form(form): Form<RegisterForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;

    let page = |error: Option<&'static str>, status: InviteStatus, email_taken: bool| {
        render(&RegisterPage {
            user: None,
            csrf: csrf.value(),
            token: &token,
            valid: status == InviteStatus::Valid,
            invalid_reason: status.message(),
            name: form.name.trim(),
            email: form.email.trim(),
            error,
            email_taken,
            min_password_len: MIN_PASSWORD_LEN,
        })
    };

    if let Err(error) = validate_registration(&form) {
        return page(Some(error), InviteStatus::Valid, false);
    }

    let registration = Registration {
        name: form.name.trim(),
        email: form.email.trim(),
        password: &form.password,
    };
    let user_id = match invites::redeem(&state.db, &token, registration).await {
        Ok(id) => id,
        Err(RedeemError::InvalidInvite) => {
            let status = invites::status(&state.db, &token).await?;
            // Valid again by now (a race): show the plain reason anyway.
            let status = if status == InviteStatus::Valid {
                InviteStatus::UsedUp
            } else {
                status
            };
            return page(None, status, false);
        }
        Err(RedeemError::EmailTaken) => {
            return page(
                Some(
                    "Er bestaat al een account met dit e-mailadres. Log in met dat account, of vul een ander e-mailadres in als je je hebt vergist.",
                ),
                InviteStatus::Valid,
                true,
            );
        }
        Err(RedeemError::Database(err)) => return Err(AppError::Database(err)),
        Err(RedeemError::Other(err)) => return Err(AppError::Other(err)),
    };

    tracing::info!(user_id, "new participant registered");
    log_attempt(
        &state,
        time_util::now(),
        form.email.trim(),
        Some(user_id),
        ip,
        "registered",
    )
    .await?;
    let cookie = start_session(&state, user_id, true).await?;
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}

// ---------------------------------------------------------------------------
// Password reset via a link from the admin
// ---------------------------------------------------------------------------

#[derive(Template)]
#[template(path = "reset.html")]
struct ResetPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    token: &'a str,
    /// The account's name, when the link is valid.
    name: Option<&'a str>,
    email: &'a str,
    error: Option<&'a str>,
    min_password_len: usize,
}

pub async fn reset_form(
    State(state): State<AppState>,
    csrf: CsrfToken,
    Path(token): Path<String>,
) -> AppResult<Response> {
    let target = resets::target(&state.db, &token).await?;
    render(&ResetPage {
        user: None,
        csrf: csrf.value(),
        token: &token,
        name: target.as_ref().map(|t| t.name.as_str()),
        email: target.as_ref().map_or("", |t| t.email.as_str()),
        error: None,
        min_password_len: MIN_PASSWORD_LEN,
    })
}

#[derive(Deserialize)]
pub struct ResetForm {
    csrf: String,
    password: String,
    password_confirm: String,
}

fn validate_new_password(form: &ResetForm) -> Result<(), &'static str> {
    if form.password.chars().count() < MIN_PASSWORD_LEN {
        return Err("Je wachtwoord moet minimaal 10 tekens lang zijn.");
    }
    if form.password.len() > 1024 {
        return Err("Je wachtwoord is te lang.");
    }
    if form.password != form.password_confirm {
        return Err("De wachtwoorden komen niet overeen.");
    }
    Ok(())
}

pub async fn reset(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    ClientIp(ip): ClientIp,
    Path(token): Path<String>,
    Form(form): Form<ResetForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let Some(target) = resets::target(&state.db, &token).await? else {
        return render(&ResetPage {
            user: None,
            csrf: csrf.value(),
            token: &token,
            name: None,
            email: "",
            error: None,
            min_password_len: MIN_PASSWORD_LEN,
        });
    };
    if let Err(error) = validate_new_password(&form) {
        return render(&ResetPage {
            user: None,
            csrf: csrf.value(),
            token: &token,
            name: Some(&target.name),
            email: &target.email,
            error: Some(error),
            min_password_len: MIN_PASSWORD_LEN,
        });
    }
    let user_id = match resets::redeem(&state.db, &token, &form.password).await {
        Ok(id) => id,
        // Used or expired between the check above and now.
        Err(ResetError::InvalidLink) => {
            return render(&ResetPage {
                user: None,
                csrf: csrf.value(),
                token: &token,
                name: None,
                email: "",
                error: None,
                min_password_len: MIN_PASSWORD_LEN,
            });
        }
        Err(ResetError::Database(err)) => return Err(AppError::Database(err)),
        Err(ResetError::Other(err)) => return Err(AppError::Other(err)),
    };
    // A new password also lifts a lockout from failed logins.
    state.login_guard.success(&target.email);
    tracing::info!(user_id, "password reset");
    log_attempt(
        &state,
        time_util::now(),
        &target.email,
        Some(user_id),
        ip,
        "reset",
    )
    .await?;
    let cookie = start_session(&state, user_id, true).await?;
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}
