//! Login, logout and registration through an invite link.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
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
use crate::invites::{self, RedeemError, Registration};
use crate::state::AppState;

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

pub async fn login_form(MaybeUser(user): MaybeUser, csrf: CsrfToken) -> AppResult<Response> {
    if user.is_some() {
        return Ok(Redirect::to("/").into_response());
    }
    render(&LoginPage {
        user: None,
        csrf: csrf.value(),
        email: "",
        error: None,
    })
}

#[derive(Deserialize)]
pub struct LoginForm {
    csrf: String,
    email: String,
    password: String,
}

pub async fn login(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    Form(form): Form<LoginForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;
    let email = form.email.trim();

    let row = sqlx::query!(
        r#"SELECT id AS "id!", password_hash FROM users WHERE email = ? COLLATE NOCASE"#,
        email
    )
    .fetch_optional(&state.db)
    .await?;

    let user_id = match row {
        Some(row) => verify_password(&form.password, &row.password_hash).then_some(row.id),
        None => {
            burn_password_check(&form.password);
            None
        }
    };
    let Some(user_id) = user_id else {
        return render(&LoginPage {
            user: None,
            csrf: csrf.value(),
            email,
            error: Some("Onbekende combinatie van e-mailadres en wachtwoord."),
        });
    };

    let cookie = start_session(&state, user_id).await?;
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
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
    name: &'a str,
    email: &'a str,
    error: Option<&'a str>,
    min_password_len: usize,
}

pub async fn register_form(
    State(state): State<AppState>,
    csrf: CsrfToken,
    Path(token): Path<String>,
) -> AppResult<Response> {
    let valid = invites::is_valid(&state.db, &token).await?;
    render(&RegisterPage {
        user: None,
        csrf: csrf.value(),
        token: &token,
        valid,
        name: "",
        email: "",
        error: None,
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
    let name = form.name.trim();
    let email = form.email.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("Vul een naam in van maximaal 40 tekens.");
    }
    if email.len() > 254 || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err("Vul een geldig e-mailadres in.");
    }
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

pub async fn register(
    State(state): State<AppState>,
    csrf: CsrfToken,
    jar: CookieJar,
    Path(token): Path<String>,
    Form(form): Form<RegisterForm>,
) -> AppResult<Response> {
    csrf.verify(&form.csrf)?;

    let page_with_error = |error: &'static str, valid: bool| {
        render(&RegisterPage {
            user: None,
            csrf: csrf.value(),
            token: &token,
            valid,
            name: form.name.trim(),
            email: form.email.trim(),
            error: Some(error),
            min_password_len: MIN_PASSWORD_LEN,
        })
    };

    if let Err(error) = validate_registration(&form) {
        return page_with_error(error, true);
    }

    let registration = Registration {
        name: form.name.trim(),
        email: form.email.trim(),
        password: &form.password,
    };
    let user_id = match invites::redeem(&state.db, &token, registration).await {
        Ok(id) => id,
        Err(RedeemError::InvalidInvite) => {
            return page_with_error(
                "Deze uitnodiging is ongeldig, verlopen of al gebruikt.",
                false,
            );
        }
        Err(RedeemError::EmailTaken) => {
            return page_with_error(
                "Er bestaat al een account met dit e-mailadres. Log in of vraag de beheerder om hulp.",
                true,
            );
        }
        Err(RedeemError::Database(err)) => return Err(AppError::Database(err)),
        Err(RedeemError::Other(err)) => return Err(AppError::Other(err)),
    };

    tracing::info!(user_id, "new participant registered");
    let cookie = start_session(&state, user_id).await?;
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}
