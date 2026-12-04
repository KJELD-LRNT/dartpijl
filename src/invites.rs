//! Invite links: the only way to register.

use sqlx::SqlitePool;

use crate::auth::{hash_password, hash_token, random_token};
use crate::time_util::{DAY, now};

pub struct NewInvite {
    pub created_by: Option<i64>,
    pub max_uses: i64,
    pub valid_days: i64,
    pub grants_admin: bool,
    pub note: Option<String>,
}

/// Create an invite and return the plain token (shown once, stored hashed).
pub async fn create(db: &SqlitePool, invite: NewInvite) -> Result<String, sqlx::Error> {
    let token = random_token();
    let token_hash = hash_token(&token);
    let created_at = now();
    let expires_at = created_at + invite.valid_days.max(1) * DAY;
    let max_uses = invite.max_uses.max(1);
    sqlx::query!(
        "INSERT INTO invites (token_hash, created_by, max_uses, grants_admin, note, expires_at, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
        token_hash,
        invite.created_by,
        max_uses,
        invite.grants_admin,
        invite.note,
        expires_at,
        created_at
    )
    .execute(db)
    .await?;
    Ok(token)
}

/// What an invite link is worth right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteStatus {
    Valid,
    /// No invite with this token (mistyped or cut-off link).
    Unknown,
    Revoked,
    Expired,
    UsedUp,
}

impl InviteStatus {
    /// The explanation shown on the registration page.
    pub fn message(self) -> &'static str {
        match self {
            Self::Valid => "",
            Self::Unknown => {
                "Deze uitnodigingslink klopt niet. Controleer of je de hele link hebt gekopieerd, of vraag de beheerder om een nieuwe."
            }
            Self::Revoked => {
                "Deze uitnodiging is ingetrokken. Vraag de beheerder om een nieuwe link."
            }
            Self::Expired => "Deze uitnodiging is verlopen. Vraag de beheerder om een nieuwe link.",
            Self::UsedUp => {
                "Deze uitnodiging is al gebruikt. Heb je je al aangemeld? Log dan in. Anders kan de beheerder je een nieuwe link sturen."
            }
        }
    }
}

/// The state of an invite. Revoked wins over expired, expired over used up.
pub async fn status(db: &SqlitePool, token: &str) -> Result<InviteStatus, sqlx::Error> {
    let token_hash = hash_token(token);
    let row = sqlx::query!(
        "SELECT expires_at, uses, max_uses, revoked_at FROM invites WHERE token_hash = ?",
        token_hash
    )
    .fetch_optional(db)
    .await?;
    Ok(match row {
        None => InviteStatus::Unknown,
        Some(r) if r.revoked_at.is_some() => InviteStatus::Revoked,
        Some(r) if r.expires_at <= now() => InviteStatus::Expired,
        Some(r) if r.uses >= r.max_uses => InviteStatus::UsedUp,
        Some(_) => InviteStatus::Valid,
    })
}

/// Returns whether the invite exists, is not expired and has uses left.
pub async fn is_valid(db: &SqlitePool, token: &str) -> Result<bool, sqlx::Error> {
    Ok(status(db, token).await? == InviteStatus::Valid)
}

#[derive(Debug, thiserror::Error)]
pub enum RedeemError {
    #[error("invite invalid, expired or used up")]
    InvalidInvite,
    #[error("email already registered")]
    EmailTaken,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct Registration<'a> {
    pub name: &'a str,
    pub email: &'a str,
    pub password: &'a str,
}

/// Atomically consume one use of the invite and create the user.
pub async fn redeem(
    db: &SqlitePool,
    token: &str,
    registration: Registration<'_>,
) -> Result<i64, RedeemError> {
    let password_hash = hash_password(registration.password)?;
    let token_hash = hash_token(token);
    let now = now();

    let mut tx = db.begin().await?;
    let grants_admin = sqlx::query_scalar!(
        "UPDATE invites SET uses = uses + 1
         WHERE token_hash = ? AND expires_at > ? AND uses < max_uses AND revoked_at IS NULL
         RETURNING grants_admin",
        token_hash,
        now
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(RedeemError::InvalidInvite)?;

    let taken = sqlx::query_scalar!(
        "SELECT 1 FROM users WHERE email = ? COLLATE NOCASE",
        registration.email
    )
    .fetch_optional(&mut *tx)
    .await?;
    if taken.is_some() {
        return Err(RedeemError::EmailTaken);
    }

    let user_id = sqlx::query_scalar!(
        r#"INSERT INTO users (name, email, password_hash, is_admin, created_at)
           VALUES (?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        registration.name,
        registration.email,
        password_hash,
        grants_admin,
        now
    )
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at)
         VALUES (?, 'register', 'user', CAST(? AS TEXT), ?)",
        user_id,
        user_id,
        now
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(user_id)
}

/// Revoke an invite (by rowid) so the link stops working. Returns false when
/// there is no such invite or it was already revoked.
pub async fn revoke(db: &SqlitePool, id: i64, by: i64) -> Result<bool, sqlx::Error> {
    let now = now();
    let mut tx = db.begin().await?;
    let done = sqlx::query!(
        "UPDATE invites SET revoked_at = ? WHERE rowid = ? AND revoked_at IS NULL",
        now,
        id
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if done {
        sqlx::query!(
            "INSERT INTO audit_log (user_id, action, entity, entity_id, created_at)
             VALUES (?, 'invite_revoked', 'invite', CAST(? AS TEXT), ?)",
            by,
            id,
            now
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(done)
}
