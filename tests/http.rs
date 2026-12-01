//! End-to-end tests against the full router with an in-memory database.

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use oche::config::Config;
use oche::invites::{self, NewInvite};
use oche::{AppState, db};
use tower::ServiceExt;

struct TestApp {
    app: Router,
    state: AppState,
}

async fn test_app(peer: &str) -> TestApp {
    let pool = db::connect_in_memory().await.expect("database");
    let config = Config {
        cookie_secure: false,
        public_url: "http://oche.test".to_owned(),
        ..Config::default()
    };
    let state = AppState::new(pool, config);
    let peer: SocketAddr = peer.parse().expect("peer address");
    let app = oche::router(state.clone()).layer(MockConnectInfo(peer));
    TestApp { app, state }
}

struct Reply {
    status: StatusCode,
    location: Option<String>,
    cookies: Vec<String>,
    body: String,
}

async fn send(app: &Router, req: Request<Body>) -> Reply {
    let response = app.clone().oneshot(req).await.expect("response");
    let status = response.status();
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let cookies = response
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .map(str::to_owned)
        .collect();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        location,
        cookies,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

fn get(uri: &str, cookie: &str) -> Request<Body> {
    Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("request")
}

fn post(uri: &str, cookie: &str, form: &str) -> Request<Body> {
    Request::post(uri)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .expect("request")
}

/// Extract `name=value` for the given cookie from Set-Cookie headers.
fn cookie<'a>(reply: &'a Reply, name: &str) -> Option<&'a str> {
    reply
        .cookies
        .iter()
        .find(|c| c.starts_with(&format!("{name}=")))
        .map(String::as_str)
}

fn csrf_value(cookie: &str) -> &str {
    cookie.split_once('=').map(|(_, v)| v).unwrap_or_default()
}

async fn invite(state: &AppState, admin: bool) -> String {
    invites::create(
        &state.db,
        NewInvite {
            created_by: None,
            max_uses: 1,
            valid_days: 7,
            grants_admin: admin,
            note: None,
        },
    )
    .await
    .expect("invite")
}

/// Register through an invite and return the cookie header for the session.
async fn register(t: &TestApp, token: &str, email: &str) -> String {
    let page = send(&t.app, get(&format!("/invite/{token}"), "")).await;
    assert_eq!(page.status, StatusCode::OK);
    let csrf = cookie(&page, "oche_csrf").expect("csrf cookie").to_owned();
    let form = format!(
        "csrf={}&name=Piet&email={email}&password=geheim-wachtwoord&password_confirm=geheim-wachtwoord",
        csrf_value(&csrf)
    );
    let reply = send(&t.app, post(&format!("/invite/{token}"), &csrf, &form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "body: {}", reply.body);
    let session = cookie(&reply, "oche_session").expect("session cookie");
    format!("{csrf}; {session}")
}

#[tokio::test]
async fn healthz_is_public() {
    let t = test_app("203.0.113.1:5000").await;
    let reply = send(&t.app, get("/healthz", "")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, "ok");
}

#[tokio::test]
async fn home_requires_login() {
    let t = test_app("203.0.113.1:5000").await;
    let reply = send(&t.app, get("/", "")).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER);
    assert_eq!(reply.location.as_deref(), Some("/login"));
}

#[tokio::test]
async fn invite_register_logout_login() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, false).await;
    let cookies = register(&t, &token, "piet@example.nl").await;

    let home = send(&t.app, get("/", &cookies)).await;
    assert_eq!(home.status, StatusCode::OK);
    assert!(home.body.contains("Welkom, Piet!"));

    // The invite is single use.
    let again = send(&t.app, get(&format!("/invite/{token}"), "")).await;
    assert!(again.body.contains("ongeldig, verlopen of al gebruikt"));

    // Logout ends the session server-side.
    let csrf_cookie = cookies.split("; ").next().expect("csrf");
    let logout = send(
        &t.app,
        post(
            "/logout",
            &cookies,
            &format!("csrf={}", csrf_value(csrf_cookie)),
        ),
    )
    .await;
    assert_eq!(logout.status, StatusCode::SEE_OTHER);
    let after = send(&t.app, get("/", &cookies)).await;
    assert_eq!(after.location.as_deref(), Some("/login"));

    // Wrong password, then the right one (e-mail is case-insensitive).
    let form = |pw: &str| {
        format!(
            "csrf={}&email=PIET@example.nl&password={pw}",
            csrf_value(csrf_cookie)
        )
    };
    let wrong = send(&t.app, post("/login", csrf_cookie, &form("fout"))).await;
    assert_eq!(wrong.status, StatusCode::OK);
    assert!(wrong.body.contains("Onbekende combinatie"));
    let right = send(
        &t.app,
        post("/login", csrf_cookie, &form("geheim-wachtwoord")),
    )
    .await;
    assert_eq!(right.status, StatusCode::SEE_OTHER);
    assert!(cookie(&right, "oche_session").is_some());
}

#[tokio::test]
async fn post_without_csrf_is_rejected() {
    let t = test_app("203.0.113.1:5000").await;
    let reply = send(
        &t.app,
        post(
            "/login",
            "oche_csrf=".to_owned().as_str(),
            "csrf=&email=a@b.nl&password=x",
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn admin_requires_admin_network() {
    // Admin user, but connecting from a public address.
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, true).await;
    let cookies = register(&t, &token, "admin@example.nl").await;
    let reply = send(&t.app, get("/admin", &cookies)).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn admin_via_tailscale_can_create_invites() {
    let t = test_app("100.101.102.103:5000").await;
    let token = invite(&t.state, true).await;
    let cookies = register(&t, &token, "admin@example.nl").await;

    let dashboard = send(&t.app, get("/admin", &cookies)).await;
    assert_eq!(dashboard.status, StatusCode::OK);
    assert!(dashboard.body.contains("Uitnodiging maken"));

    let csrf_cookie = cookies.split("; ").next().expect("csrf");
    let form = format!(
        "csrf={}&note=werk&max_uses=20&valid_days=7",
        csrf_value(csrf_cookie)
    );
    let created = send(&t.app, post("/admin/invites", &cookies, &form)).await;
    assert_eq!(created.status, StatusCode::OK);
    assert!(created.body.contains("http://oche.test/invite/"));
}

#[tokio::test]
async fn non_admin_on_tailscale_is_forbidden() {
    let t = test_app("100.101.102.103:5000").await;
    let token = invite(&t.state, false).await;
    let cookies = register(&t, &token, "piet@example.nl").await;
    let reply = send(&t.app, get("/admin", &cookies)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn team_picks_trigger_limits_two_per_category() {
    let t = test_app("203.0.113.1:5000").await;
    let db = &t.state.db;
    sqlx::query("INSERT INTO tournaments (id, name, start_at, deadline_at, created_at) VALUES (1, 'WK', 0, 0, 0)")
        .execute(db)
        .await
        .expect("tournament");
    for (id, name) in [(1, "A1"), (2, "A2"), (3, "A3")] {
        sqlx::query(
            "INSERT INTO players (id, tournament_id, name, category) VALUES (?, 1, ?, 'A')",
        )
        .bind(id)
        .bind(name)
        .execute(db)
        .await
        .expect("player");
    }
    sqlx::query("INSERT INTO users (id, name, email, password_hash, created_at) VALUES (1, 'P', 'p@x.nl', 'x', 0)")
        .execute(db)
        .await
        .expect("user");
    sqlx::query("INSERT INTO teams (id, user_id, tournament_id) VALUES (1, 1, 1)")
        .execute(db)
        .await
        .expect("team");
    for player in [1, 2] {
        sqlx::query("INSERT INTO team_picks (team_id, player_id) VALUES (1, ?)")
            .bind(player)
            .execute(db)
            .await
            .expect("pick");
    }
    let third = sqlx::query("INSERT INTO team_picks (team_id, player_id) VALUES (1, 3)")
        .execute(db)
        .await;
    assert!(third.is_err(), "third pick in category A must be refused");
}

#[tokio::test]
async fn login_posts_are_rate_limited() {
    let t = test_app("203.0.113.1:5000").await;
    let csrf = "a".repeat(64);
    let cookie = format!("oche_csrf={csrf}");
    let form = format!("csrf={csrf}&email=a@b.nl&password=x");
    // Argon2 is slow in debug builds, so a slot may refill during the loop;
    // allow a little slack beyond the burst of 10.
    let mut limited_after = None;
    for attempt in 1..=14 {
        if send(&t.app, post("/login", &cookie, &form)).await.status
            == StatusCode::TOO_MANY_REQUESTS
        {
            limited_after = Some(attempt);
            break;
        }
    }
    let attempt = limited_after.expect("login must be rate limited");
    assert!(attempt > 10, "limited too early, at attempt {attempt}");
    // Loading the page is never limited.
    assert_eq!(send(&t.app, get("/login", "")).await.status, StatusCode::OK);
}
