//! Admin: recent login attempts (the in-app fail2ban's log).

use askama::Template;
use axum::extract::State;
use axum::response::Response;

use crate::auth::{AdminUser, User};
use crate::csrf::CsrfToken;
use crate::error::AppResult;
use crate::routes::render;
use crate::state::AppState;
use crate::time_util::{format_dutch, now};

struct Row {
    at: String,
    email: String,
    name: Option<String>,
    ip: String,
    outcome: String,
}

struct ActiveRow {
    name: String,
    email: String,
    at: String,
}

struct IpRow {
    ip: String,
    failed: i64,
}

#[derive(Template)]
#[template(path = "admin/logins.html")]
struct LoginsPage<'a> {
    user: Option<&'a User>,
    csrf: &'a str,
    rows: Vec<Row>,
    active: Vec<ActiveRow>,
    top_ips: Vec<IpRow>,
    failed_day: i64,
    blocked_day: i64,
}

pub async fn show(
    State(state): State<AppState>,
    AdminUser(user): AdminUser,
    csrf: CsrfToken,
) -> AppResult<Response> {
    let since = now() - 24 * 3600;
    let rows = sqlx::query!(
        r#"SELECT l.created_at, l.email, u.name AS "name?", l.ip, l.outcome
           FROM login_log l LEFT JOIN users u ON u.id = l.user_id
           ORDER BY l.id DESC LIMIT 200"#
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| Row {
        at: format_dutch(r.created_at),
        email: r.email,
        name: r.name,
        ip: r.ip,
        outcome: r.outcome,
    })
    .collect();
    let week = now() - 7 * 24 * 3600;
    let active = sqlx::query!(
        r#"SELECT name, email, last_seen_at AS "at!: i64" FROM users
           WHERE last_seen_at >= ? ORDER BY last_seen_at DESC"#,
        week
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| ActiveRow {
        name: r.name,
        email: r.email,
        at: format_dutch(r.at),
    })
    .collect();
    let top_ips = sqlx::query!(
        r#"SELECT ip, COUNT(*) AS "failed!: i64" FROM login_log
           WHERE outcome != 'ok' AND created_at >= ?
           GROUP BY ip ORDER BY 2 DESC LIMIT 10"#,
        since
    )
    .fetch_all(&state.db)
    .await?
    .into_iter()
    .map(|r| IpRow {
        ip: r.ip,
        failed: r.failed,
    })
    .collect();
    let counts = sqlx::query!(
        r#"SELECT COALESCE(SUM(outcome = 'failed'), 0) AS "failed!: i64",
                  COALESCE(SUM(outcome = 'blocked'), 0) AS "blocked!: i64"
           FROM login_log WHERE created_at >= ?"#,
        since
    )
    .fetch_one(&state.db)
    .await?;
    render(&LoginsPage {
        user: Some(&user),
        csrf: csrf.value(),
        rows,
        active,
        top_ips,
        failed_day: counts.failed,
        blocked_day: counts.blocked,
    })
}
