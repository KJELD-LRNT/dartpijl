//! Periodic background work, run by a single `tokio::time::interval`:
//! session cleanup every minute, an hourly database snapshot and, with a
//! TheSportsDB key, the result sync every `sync_interval_minutes`.

use std::time::{Duration, Instant};

use crate::auth::delete_expired_sessions;
use crate::state::AppState;
use crate::time_util::now;
use crate::{backup, standings, sync, tournament};

const BACKUP_EVERY: Duration = Duration::from_secs(60 * 60);

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        // The cache may be stale after a deploy that changed the rules.
        if let Err(err) = refresh_standings(&state).await {
            tracing::error!(error = ?err, "initial standings refresh failed");
        }
        let mut last_backup: Option<Instant> = None;
        let mut last_sync: Option<Instant> = None;
        let sync_every = Duration::from_secs(state.config.sync_interval_minutes.max(5) * 60);
        if state.sync.is_some() {
            tracing::info!(minutes = sync_every.as_secs() / 60, "result sync enabled");
        }
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if let Err(err) = cleanup(&state).await {
                tracing::error!(error = ?err, "session cleanup failed");
            }
            if last_backup.is_none_or(|t| t.elapsed() >= BACKUP_EVERY) {
                let dir = state.config.backup_dir();
                match backup::run(&state.db, &dir, state.config.backup_keep).await {
                    Ok(path) => tracing::info!(path = %path.display(), "backup written"),
                    Err(err) => tracing::error!(error = ?err, "backup failed"),
                }
                // Also after a failure: retry in an hour, not every minute.
                last_backup = Some(Instant::now());
            }
            if state.sync.is_some() && last_sync.is_none_or(|t| t.elapsed() >= sync_every) {
                run_sync(&state, false).await;
                last_sync = Some(Instant::now());
            }
        }
    });
}

async fn refresh_standings(state: &AppState) -> anyhow::Result<()> {
    if let Some(t) = tournament::current(&state.db).await? {
        standings::refresh(&state.db, t.id).await?;
    }
    Ok(())
}

async fn cleanup(state: &AppState) -> anyhow::Result<()> {
    let removed = delete_expired_sessions(&state.db).await?;
    if removed > 0 {
        tracing::debug!(removed, "expired sessions removed");
    }
    let cutoff = crate::time_util::now() - 30 * 24 * 3600;
    sqlx::query!("DELETE FROM login_log WHERE created_at < ?", cutoff)
        .execute(&state.db)
        .await?;
    // Used or expired reset links are of no use; the audit log keeps the event.
    let now = crate::time_util::now();
    sqlx::query!(
        "DELETE FROM password_resets WHERE used_at IS NOT NULL OR expires_at < ?",
        now
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

/// Run one sync now, logging failures for the admin. Returns a Dutch
/// one-line summary.
pub async fn run_sync(state: &AppState, force: bool) -> String {
    let Some(source) = state.sync.clone() else {
        return "Automatische uitslagen staan uit (geen TheSportsDB-sleutel ingesteld).".to_owned();
    };
    let _guard = state.sync_lock.lock().await;
    match sync::run_once(&state.db, source.as_ref(), now(), force).await {
        Ok(s) => {
            if s.results > 0 || s.start_times > 0 || s.linked_players > 0 {
                tracing::info!(?s, "sync done");
            }
            format!(
                "Bijgewerkt: {} dagen, {} partijen bij de bron, {} uitslagen, {} starttijden, {} spelers gekoppeld.",
                s.days.len(),
                s.fixtures,
                s.results,
                s.start_times,
                s.linked_players
            )
        }
        Err(err) => {
            tracing::error!(error = %err, "sync failed");
            match sync::record_failure(&state.db, &err, now()).await {
                Ok(message) => message,
                Err(e) => {
                    tracing::error!(error = %e, "could not write sync log");
                    format!("Synchroniseren mislukt: {err}")
                }
            }
        }
    }
}
