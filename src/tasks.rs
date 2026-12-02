//! Periodic background work, run by a single `tokio::time::interval`:
//! session cleanup every minute and an hourly database snapshot.

use std::time::{Duration, Instant};

use crate::auth::delete_expired_sessions;
use crate::state::AppState;
use crate::{backup, standings, tournament};

const BACKUP_EVERY: Duration = Duration::from_secs(60 * 60);

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        // The cache may be stale after a deploy that changed the rules.
        if let Err(err) = refresh_standings(&state).await {
            tracing::error!(error = ?err, "initial standings refresh failed");
        }
        let mut last_backup: Option<Instant> = None;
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
    Ok(())
}
