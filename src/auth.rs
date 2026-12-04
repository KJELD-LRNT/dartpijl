//! Passwords, tokens, sessions and the user extractors.

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Redirect, Response};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::error::AppError;
use crate::state::AppState;
use crate::time_util::{DAY, now};

pub const SESSION_COOKIE: &str = "dartpijl_session";
pub const MIN_PASSWORD_LEN: usize = 10;

// ---------------------------------------------------------------------------
// Tokens and passwords
// ---------------------------------------------------------------------------

/// 32 random bytes, hex encoded.
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes[..]);
    hex::encode(bytes)
}

/// Tokens are stored hashed, so a leaked database does not leak live links
/// or sessions.
pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("password hashing failed: {e}"))
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

/// Spend the same time as a real check when the user does not exist, so login
/// timing does not reveal which e-mail addresses are registered.
pub fn burn_password_check(password: &str) {
    static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let hash = DUMMY.get_or_init(|| hash_password("dummy-password").unwrap_or_default());
    let _ = verify_password(password, hash);
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// Create a session for `user_id` and return the cookie to set.
/// How long a session lasts when "ingelogd blijven" is off: the cookie goes
/// when the browser closes, and the server forgets it after half a day.
const SHORT_SESSION_SECS: i64 = 12 * 3600;

/// Start a session. With `remember` the cookie and the session last
/// `session_days` (30 by default); without it, until the browser closes.
pub async fn start_session(
    state: &AppState,
    user_id: i64,
    remember: bool,
) -> Result<Cookie<'static>, sqlx::Error> {
    let token = random_token();
    let id = hash_token(&token);
    let created_at = now();
    let expires_at = if remember {
        created_at + state.config.session_days * DAY
    } else {
        created_at + SHORT_SESSION_SECS
    };
    sqlx::query!(
        "INSERT INTO sessions (id, user_id, expires_at, created_at) VALUES (?, ?, ?, ?)",
        id,
        user_id,
        expires_at,
        created_at
    )
    .execute(&state.db)
    .await?;

    let cookie = Cookie::build((SESSION_COOKIE, token))
        .path("/")
        .http_only(true)
        .secure(state.config.cookie_secure)
        .same_site(SameSite::Lax);
    Ok(if remember {
        cookie
            .max_age(time::Duration::days(state.config.session_days))
            .build()
    } else {
        cookie.build()
    })
}

pub async fn end_session(db: &SqlitePool, jar: &CookieJar) -> Result<(), sqlx::Error> {
    if let Some(cookie) = jar.get(SESSION_COOKIE) {
        let id = hash_token(cookie.value());
        sqlx::query!("DELETE FROM sessions WHERE id = ?", id)
            .execute(db)
            .await?;
    }
    Ok(())
}

pub fn removal_cookie() -> Cookie<'static> {
    Cookie::build((SESSION_COOKIE, "")).path("/").build()
}

pub async fn delete_expired_sessions(db: &SqlitePool) -> Result<u64, sqlx::Error> {
    let now = now();
    let result = sqlx::query!("DELETE FROM sessions WHERE expires_at <= ?", now)
        .execute(db)
        .await?;
    Ok(result.rows_affected())
}

// ---------------------------------------------------------------------------
// Extractors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub is_admin: bool,
}

/// How often `users.last_seen_at` is refreshed, in seconds.
const LAST_SEEN_EVERY: i64 = 5 * 60;

async fn user_from_parts(parts: &mut Parts, state: &AppState) -> Result<Option<User>, AppError> {
    if let Some(user) = parts.extensions.get::<User>() {
        return Ok(Some(user.clone()));
    }
    let jar = CookieJar::from_headers(&parts.headers);
    let Some(cookie) = jar.get(SESSION_COOKIE) else {
        return Ok(None);
    };
    let id = hash_token(cookie.value());
    let now = now();
    let Some(row) = sqlx::query!(
        r#"SELECT u.id AS "id!", u.name, u.email, u.is_admin, u.last_seen_at
           FROM sessions s JOIN users u ON u.id = s.user_id
           WHERE s.id = ? AND s.expires_at > ?"#,
        id,
        now
    )
    .fetch_optional(&state.db)
    .await?
    else {
        return Ok(None);
    };
    // "Laatst actief" for the admin; one write per few minutes at most.
    if row
        .last_seen_at
        .is_none_or(|seen| now - seen >= LAST_SEEN_EVERY)
    {
        sqlx::query!(
            "UPDATE users SET last_seen_at = ? WHERE id = ?",
            now,
            row.id
        )
        .execute(&state.db)
        .await?;
    }
    let user = User {
        id: row.id,
        name: row.name,
        email: row.email,
        is_admin: row.is_admin,
    };
    parts.extensions.insert(user.clone());
    Ok(Some(user))
}

/// The logged-in user, if any.
pub struct MaybeUser(pub Option<User>);

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        Ok(MaybeUser(user_from_parts(parts, state).await?))
    }
}

/// A logged-in user; redirects to `/login` otherwise.
pub struct CurrentUser(pub User);

pub enum AuthRejection {
    Login,
    App(AppError),
}

impl IntoResponse for AuthRejection {
    fn into_response(self) -> Response {
        match self {
            AuthRejection::Login => Redirect::to("/login").into_response(),
            AuthRejection::App(err) => err.into_response(),
        }
    }
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        match user_from_parts(parts, state).await {
            Ok(Some(user)) => Ok(CurrentUser(user)),
            Ok(None) => Err(AuthRejection::Login),
            Err(err) => Err(AuthRejection::App(err)),
        }
    }
}

/// A logged-in admin. Combine with the admin network middleware.
pub struct AdminUser(pub User);

impl FromRequestParts<AppState> for AdminUser {
    type Rejection = AuthRejection;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let CurrentUser(user) = CurrentUser::from_request_parts(parts, state).await?;
        if user.is_admin {
            Ok(AdminUser(user))
        } else {
            Err(AuthRejection::App(AppError::Forbidden))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let hash = hash_password("correct horse battery").expect("hash");
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &hash));
        assert!(!verify_password("wrong", &hash));
        assert!(!verify_password("anything", "not-a-hash"));
    }

    #[test]
    fn tokens_are_random_and_hashed() {
        let a = random_token();
        let b = random_token();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(hash_token(&a), hash_token(&a));
        assert_ne!(hash_token(&a), a);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeleteUserError {
    #[error("no such user")]
    NotFound,
    #[error("an admin cannot delete their own account")]
    OwnAccount,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Delete a participant and everything that is theirs (sessions, team,
/// predictions, bonus answers, reset links: `ON DELETE CASCADE`). The audit
/// log keeps who it was. Returns the deleted name; refresh the standings after.
pub async fn delete_user(db: &SqlitePool, id: i64, by: i64) -> Result<String, DeleteUserError> {
    if id == by {
        return Err(DeleteUserError::OwnAccount);
    }
    let mut tx = db.begin().await?;
    let row = sqlx::query!("SELECT name, email FROM users WHERE id = ?", id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(DeleteUserError::NotFound)?;
    sqlx::query!("DELETE FROM users WHERE id = ?", id)
        .execute(&mut *tx)
        .await?;
    let details = format!("{} <{}>", row.name, row.email);
    let ts = now();
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (?, 'user_deleted', 'user', CAST(? AS TEXT), ?, ?)",
        by,
        id,
        details,
        ts
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row.name)
}
