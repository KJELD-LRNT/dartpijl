//! Creating accounts outside the invite flow (the installer's first admin).

use sqlx::SqlitePool;

use crate::auth::{MIN_PASSWORD_LEN, hash_password};
use crate::time_util::now;

/// Check name, e-mail and password. Messages are Dutch (shown in the
/// registration form and by the installer).
pub fn validate(name: &str, email: &str, password: &str) -> Result<(), &'static str> {
    let name = name.trim();
    let email = email.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("Vul een naam in van maximaal 40 tekens.");
    }
    if email.len() > 254 || !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err("Vul een geldig e-mailadres in.");
    }
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err("Je wachtwoord moet minimaal 10 tekens lang zijn.");
    }
    if password.len() > 1024 {
        return Err("Je wachtwoord is te lang.");
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum CreateUserError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Er bestaat al een account met dit e-mailadres.")]
    EmailTaken,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub async fn create(
    db: &SqlitePool,
    name: &str,
    email: &str,
    password: &str,
    is_admin: bool,
) -> Result<i64, CreateUserError> {
    validate(name, email, password).map_err(CreateUserError::Invalid)?;
    let (name, email) = (name.trim(), email.trim());
    let taken = sqlx::query_scalar!("SELECT 1 FROM users WHERE email = ? COLLATE NOCASE", email)
        .fetch_optional(db)
        .await?;
    if taken.is_some() {
        return Err(CreateUserError::EmailTaken);
    }
    let password_hash = hash_password(password)?;
    let ts = now();
    let mut tx = db.begin().await?;
    let id = sqlx::query_scalar!(
        r#"INSERT INTO users (name, email, password_hash, is_admin, created_at)
           VALUES (?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        name,
        email,
        password_hash,
        is_admin,
        ts
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO audit_log (user_id, action, entity, entity_id, details, created_at)
         VALUES (NULL, 'create_user', 'user', CAST(? AS TEXT), ?, ?)",
        id,
        if is_admin {
            "beheerder (command line)"
        } else {
            "deelnemer (command line)"
        },
        ts
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn creates_an_admin_once() {
        let db = crate::db::connect_in_memory().await.expect("db");
        let id = create(&db, "Kjeld", "k@example.nl", "heelgeheim123", true)
            .await
            .expect("create");
        let (admin, hash): (bool, String) =
            sqlx::query_as("SELECT is_admin, password_hash FROM users WHERE id = ?")
                .bind(id)
                .fetch_one(&db)
                .await
                .expect("user");
        assert!(admin);
        assert!(crate::auth::verify_password("heelgeheim123", &hash));
        assert!(matches!(
            create(&db, "Ander", "K@EXAMPLE.nl", "heelgeheim123", false).await,
            Err(CreateUserError::EmailTaken)
        ));
        assert!(matches!(
            create(&db, "Kort", "x@y.nl", "kort", false).await,
            Err(CreateUserError::Invalid(_))
        ));
    }
}
