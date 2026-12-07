//! Dartpijl: a self-hosted PDC World Championship darts pool.
//!
//! Code, identifiers and comments are English; everything a participant sees
//! is Dutch.

pub mod auth;
pub mod backup;
pub mod bonus;
pub mod config;
pub mod csrf;
pub mod db;
pub mod draw;
pub mod error;
pub mod guard;
pub mod insights;
pub mod invites;
pub mod net;
pub mod predictions;
pub mod resets;
pub mod results;
pub mod routes;
pub mod scoring;
pub mod simulate;
pub mod standings;
pub mod state;
pub mod sync;
pub mod tasks;
pub mod team;
pub mod thesportsdb;
pub mod time_util;
pub mod tournament;
pub mod users;

pub use routes::router;
pub use state::AppState;
