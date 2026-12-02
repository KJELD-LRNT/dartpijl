//! End-to-end tests against the full router with an in-memory database.

mod common;

use axum::http::StatusCode;
use common::*;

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
    assert!(cookie(&right, "dartpijl_session").is_some());
}

#[tokio::test]
async fn post_without_csrf_is_rejected() {
    let t = test_app("203.0.113.1:5000").await;
    let reply = send(
        &t.app,
        post(
            "/login",
            "dartpijl_csrf=".to_owned().as_str(),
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
    assert!(created.body.contains("http://dartpijl.test/invite/"));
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
    let cookie = format!("dartpijl_csrf={csrf}");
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

#[tokio::test]
async fn admin_listener_counts_as_admin_network() {
    // Through `tailscale serve` the peer is loopback, not a tailnet address.
    let t = test_app("127.0.0.1:5000").await;
    let token = invite(&t.state, true).await;
    let cookies = register(&t, &token, "admin@example.nl").await;
    // On the public listener: hidden.
    let reply = send(&t.app, get("/admin", &cookies)).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    // On the admin listener: allowed.
    let admin_app = t
        .app
        .clone()
        .layer(axum::Extension(dartpijl::net::AdminListener));
    let reply = send(&admin_app, get("/admin", &cookies)).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

#[tokio::test]
async fn fonts_are_served_from_the_binary() {
    let t = test_app("203.0.113.1:5000").await;
    let font = send(
        &t.app,
        get("/static/fonts/barlow-condensed-latin-800-normal.woff2", ""),
    )
    .await;
    assert_eq!(font.status, StatusCode::OK);
    let license = send(&t.app, get("/static/fonts/OFL.txt", "")).await;
    assert!(license.body.contains("SIL Open Font License"));
    let missing = send(&t.app, get("/static/fonts/../dartpijl.css", "")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
}
