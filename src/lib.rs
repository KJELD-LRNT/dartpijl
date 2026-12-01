//! Oche: a self-hosted PDC World Championship darts pool.
//!
//! Code, identifiers and comments are English; everything a participant sees
//! is Dutch.

pub mod auth;
pub mod config;
pub mod csrf;
pub mod db;
pub mod error;
pub mod invites;
pub mod net;
pub mod routes;
pub mod state;
pub mod tasks;
pub mod time_util;

pub use routes::router;
pub use state::AppState;
