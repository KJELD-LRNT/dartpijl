//! Shared helpers for the HTTP tests.
#![allow(dead_code)]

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

pub struct TestApp {
    pub app: Router,
    pub state: AppState,
}

pub async fn test_app(peer: &str) -> TestApp {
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
