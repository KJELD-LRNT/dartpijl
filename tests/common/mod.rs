//! Shared helpers for the HTTP tests.
#![allow(dead_code)]

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use dartpijl::config::Config;
use dartpijl::invites::{self, NewInvite};
use dartpijl::{AppState, db};
use http_body_util::BodyExt;
use tower::ServiceExt;

pub struct TestApp {
    pub app: Router,
    pub state: AppState,
}

pub async fn test_app(peer: &str) -> TestApp {
    test_app_with(peer, |_| {}).await
}

/// Like `test_app`, with a change to the configuration.
pub async fn test_app_with(peer: &str, change: impl FnOnce(&mut Config)) -> TestApp {
    let pool = db::connect_in_memory().await.expect("database");
    let mut config = Config {
        cookie_secure: false,
        public_url: "http://dartpijl.test".to_owned(),
        ..Config::default()
    };
    change(&mut config);
    let state = AppState::new(pool, config);
    let peer: SocketAddr = peer.parse().expect("peer address");
    let app = dartpijl::router(state.clone()).layer(MockConnectInfo(peer));
    TestApp { app, state }
}

pub struct Reply {
    pub status: StatusCode,
    pub location: Option<String>,
    pub cookies: Vec<String>,
    pub body: String,
}

pub async fn send(app: &Router, req: Request<Body>) -> Reply {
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

pub fn get(uri: &str, cookie: &str) -> Request<Body> {
    Request::get(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("request")
}

pub fn post(uri: &str, cookie: &str, form: &str) -> Request<Body> {
    Request::post(uri)
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form.to_owned()))
        .expect("request")
}

/// Extract `name=value` for the given cookie from Set-Cookie headers.
pub fn cookie<'a>(reply: &'a Reply, name: &str) -> Option<&'a str> {
    reply
        .cookies
        .iter()
        .find(|c| c.starts_with(&format!("{name}=")))
        .map(String::as_str)
}

pub fn csrf_value(cookie: &str) -> &str {
    cookie.split_once('=').map(|(_, v)| v).unwrap_or_default()
}

pub async fn invite(state: &AppState, admin: bool) -> String {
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
pub async fn register(t: &TestApp, token: &str, email: &str) -> String {
    let page = send(&t.app, get(&format!("/invite/{token}"), "")).await;
    assert_eq!(page.status, StatusCode::OK);
    let csrf = cookie(&page, "dartpijl_csrf")
        .expect("csrf cookie")
        .to_owned();
    let form = format!(
        "csrf={}&name=Piet&email={email}&password=geheim-wachtwoord&password_confirm=geheim-wachtwoord",
        csrf_value(&csrf)
    );
    let reply = send(&t.app, post(&format!("/invite/{token}"), &csrf, &form)).await;
    assert_eq!(reply.status, StatusCode::SEE_OTHER, "body: {}", reply.body);
    let session = cookie(&reply, "dartpijl_session").expect("session cookie");
    format!("{csrf}; {session}")
}

// ---------------------------------------------------------------------------
// Tournament fixtures
// ---------------------------------------------------------------------------

pub fn sample_csv() -> String {
    let mut csv = String::from("ronde;slot;speler1;seed1;speler2;seed2;start_at\n");
    for slot in 1..=64 {
        let seed = if slot <= 32 {
            slot.to_string()
        } else {
            String::new()
        };
        let other = match slot % 3 {
            0 => "F",
            1 => "E",
            _ => "",
        };
        csv.push_str(&format!(
            "1;{slot};Speler {slot};{seed};Uitdager {slot};{other};2030-12-11 19:00\n"
        ));
    }
    csv
}

pub fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            b' ' => "+".to_owned(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub struct Setup {
    pub t: TestApp,
    pub admin: String,
    pub csrf: String,
}

/// Admin on the tailnet creates a tournament with a future deadline and
/// imports the draw.
pub async fn setup() -> Setup {
    let t = test_app("100.100.1.1:5000").await;
    let token = invite(&t.state, true).await;
    let admin = register(&t, &token, "admin@example.nl").await;
    let csrf = csrf_value(admin.split("; ").next().expect("csrf")).to_owned();

    let form = format!(
        "csrf={csrf}&name=WK+Test&start_at=2030-12-11T13%3A30&deadline_at=2030-12-11T13%3A30"
    );
    let reply = send(&t.app, post("/admin/toernooi", &admin, &form)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("Toernooi aangemaakt"), "{}", reply.body);

    let form = format!("csrf={csrf}&csv={}", encode(&sample_csv()));
    let reply = send(&t.app, post("/admin/import", &admin, &form)).await;
    assert!(
        reply.body.contains("Loting geïmporteerd: 64 partijen"),
        "{}",
        reply.body
    );
    Setup { t, admin, csrf }
}

pub async fn players_in(t: &TestApp, category: &str) -> Vec<i64> {
    sqlx::query_scalar::<_, i64>("SELECT id FROM players WHERE category = ? ORDER BY id")
        .bind(category)
        .fetch_all(&t.state.db)
        .await
        .expect("players")
}

pub async fn full_team(t: &TestApp) -> Vec<i64> {
    let mut picks = Vec::new();
    for c in ["A", "B", "C", "D", "E", "F"] {
        picks.extend(players_in(t, c).await.into_iter().take(2));
    }
    picks
}

pub fn team_form(csrf: &str, picks: &[i64], captain: Option<i64>) -> String {
    let mut form = format!("csrf={csrf}");
    for p in picks {
        form.push_str(&format!("&player={p}"));
    }
    if let Some(c) = captain {
        form.push_str(&format!("&captain={c}"));
    }
    form
}
