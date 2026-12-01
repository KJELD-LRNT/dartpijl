//! Periodic background work, run by a single `tokio::time::interval`.
//!
//! Later phases add locking sessions at their start time and refreshing the
//! standings cache here.

use std::time::Duration;

use crate::auth::delete_expired_sessions;
use crate::state::AppState;

pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            if let Err(err) = tick(&state).await {
                tracing::error!(error = ?err, "background task failed");
            }
        }
    });
}

async fn tick(state: &AppState) -> anyhow::Result<()> {
    let removed = delete_expired_sessions(&state.db).await?;
    if removed > 0 {
        tracing::debug!(removed, "expired sessions removed");
    }
    Ok(())
}
