use std::sync::Arc;

use sqlx::SqlitePool;

use crate::config::Config;
use crate::guard::LoginGuard;
use crate::thesportsdb::TheSportsDb;

#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub config: Arc<Config>,
    /// The result provider, when a key is configured.
    pub sync: Option<Arc<TheSportsDb>>,
    /// One sync at a time (background task or the admin's button).
    pub sync_lock: Arc<tokio::sync::Mutex<()>>,
    /// Failed-login counters (account and IP lockouts).
    pub login_guard: Arc<LoginGuard>,
}

impl AppState {
    pub fn new(db: SqlitePool, config: Config) -> Self {
        let sync = config.sync_key().and_then(|key| {
            match TheSportsDb::new(&config.thesportsdb_url, &key, config.thesportsdb_league) {
                Ok(source) => Some(Arc::new(source)),
                Err(err) => {
                    tracing::error!(error = %err, "result sync disabled");
                    None
                }
            }
        });
        Self {
            db,
            config: Arc::new(config),
            sync,
            sync_lock: Arc::new(tokio::sync::Mutex::new(())),
            login_guard: Arc::new(LoginGuard::default()),
        }
    }
}
