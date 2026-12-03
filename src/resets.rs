//! Password reset links. There is no e-mail: an admin makes a one-time link
//! in Beheer and passes it on. The link is valid for a day, a new link
//! replaces the old one, and using it signs the user out everywhere.

use sqlx::SqlitePool;

use crate::auth::{hash_password, hash_token, random_token};
use crate::time_util::{DAY, now};

/// Create a reset link for a user and return the plain token (shown once).
pub async fn create(
    db: &SqlitePool,
    user_id: i64,
    created_by: i64,
) -> Result<Option<String>, sqlx::Error> {
    let token = random_token();
    let token_hash = hash_token(&token);
    let now = now();
    let expires_at = now + DAY;
    let mut tx = db.begin().await?;
    let exists = sqlx::query_scalar!("SELECT 1 FROM users WHERE id = ?", user_id)
        .fetch_optional(&mut *tx)
        .await?;
    if exists.is_none() {
        return Ok(None);
    }
    // Only the newest link works.
    sqlx::query!(
        "DELETE FROM password_resets WHERE user_id = ? AND used_at IS NULL",
        user_id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO password_resets (token_hash, user_id, created_by, expires_at, created_at)
         VALUES (?, ?, ?, ?, ?)",
        token_hash,
        user_id,
        created_by,
        expires_at,
        now
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at)
         VALUES (?, 'password_reset_link', 'user', CAST(? AS TEXT), ?)",
        created_by,
        user_id,
        now
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(token))
}

pub struct ResetTarget {
    pub user_id: i64,
    pub name: String,
    pub email: String,
}

/// The user a still valid, unused link belongs to.
pub async fn target(db: &SqlitePool, token: &str) -> Result<Option<ResetTarget>, sqlx::Error> {
    let token_hash = hash_token(token);
    let now = now();
    let row = sqlx::query!(
        r#"SELECT u.id AS "id!", u.name, u.email FROM password_resets r
           JOIN users u ON u.id = r.user_id
           WHERE r.token_hash = ? AND r.used_at IS NULL AND r.expires_at > ?"#,
        token_hash,
        now
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| ResetTarget {
        user_id: r.id,
        name: r.name,
        email: r.email,
    }))
}

#[derive(Debug, thiserror::Error)]
pub enum ResetError {
    #[error("reset link invalid, expired or used")]
    InvalidLink,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Use the link: set the new password, end all sessions of the user.
pub async fn redeem(db: &SqlitePool, token: &str, password: &str) -> Result<i64, ResetError> {
    let password_hash = hash_password(password)?;
    let token_hash = hash_token(token);
    let now = now();
    let mut tx = db.begin().await?;
    let user_id = sqlx::query_scalar!(
        "UPDATE password_resets SET used_at = ?
         WHERE token_hash = ? AND used_at IS NULL AND expires_at > ?
         RETURNING user_id",
        now,
        token_hash,
        now
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ResetError::InvalidLink)?;
    sqlx::query!(
        "UPDATE users SET password_hash = ? WHERE id = ?",
        password_hash,
        user_id
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!("DELETE FROM sessions WHERE user_id = ?", user_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at)
         VALUES (?, 'password_reset', 'user', CAST(? AS TEXT), ?)",
        user_id,
        user_id,
        now
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(user_id)
}
