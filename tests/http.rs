//! End-to-end tests against the full router with an in-memory database.

mod common;

use axum::http::StatusCode;
use common::*;
use tower::ServiceExt;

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
    assert!(again.body.contains("al gebruikt"));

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
async fn admin_is_served_on_the_public_address_to_admins_only() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, true).await;
    let admin = register(&t, &token, "admin@example.nl").await;
    let reply = send(&t.app, get("/admin", &admin)).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let token = invite(&t.state, false).await;
    let piet = register(&t, &token, "piet@example.nl").await;
    let reply = send(&t.app, get("/admin", &piet)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let reply = send(&t.app, get("/admin", "")).await;
    assert_ne!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn an_email_address_registers_only_once() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, false).await;
    register(&t, &token, "piet@example.nl").await;
    // Same address, other case and stray spaces: refused, and the second
    // invite stays unused.
    for email in ["piet@example.nl", "PIET@Example.NL", "  piet@example.nl "] {
        let token = invite(&t.state, false).await;
        let page = send(&t.app, get(&format!("/invite/{token}"), "")).await;
        let csrf = cookie(&page, "dartpijl_csrf")
            .expect("csrf cookie")
            .to_owned();
        let form = format!(
            "csrf={}&name=Piet&email={}&password=geheim-wachtwoord&password_confirm=geheim-wachtwoord",
            csrf_value(&csrf),
            email.replace(' ', "+").replace('@', "%40")
        );
        let reply = send(&t.app, post(&format!("/invite/{token}"), &csrf, &form)).await;
        assert!(
            reply
                .body
                .contains("Er bestaat al een account met dit e-mailadres"),
            "{email}: {}",
            reply.body
        );
        assert!(reply.body.contains(r#"action="/login""#), "login button");
        assert!(
            dartpijl::invites::is_valid(&t.state.db, &token)
                .await
                .expect("valid")
        );
    }
    let users: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&t.state.db)
        .await
        .expect("users");
    assert_eq!(users, 1);
}

#[tokio::test]
async fn admin_can_create_and_revoke_invites() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, true).await;
    let cookies = register(&t, &token, "admin@example.nl").await;

    // The overview points at what needs doing first.
    let overview = send(&t.app, get("/admin", &cookies)).await;
    assert_eq!(overview.status, StatusCode::OK);
    assert!(
        overview.body.contains("Aandacht nodig"),
        "{}",
        overview.body
    );
    assert!(overview.body.contains("toernooi aanmaken"));
    assert!(overview.body.contains("class=\"admin-nav\""));

    let dashboard = send(&t.app, get("/admin/deelnemers", &cookies)).await;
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

    // Revoking the link stops it working at once.
    let start = created.body.find("/invite/").expect("link") + "/invite/".len();
    let new_token: String = created.body[start..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    assert!(
        dartpijl::invites::is_valid(&t.state.db, &new_token)
            .await
            .expect("valid")
    );
    let id: i64 = sqlx::query_scalar("SELECT rowid FROM invites WHERE note = 'werk'")
        .fetch_one(&t.state.db)
        .await
        .expect("invite");
    let form = format!("csrf={}", csrf_value(csrf_cookie));
    let revoked = send(
        &t.app,
        post(&format!("/admin/invites/{id}/intrekken"), &cookies, &form),
    )
    .await;
    assert_eq!(revoked.status, StatusCode::SEE_OTHER);
    assert!(
        !dartpijl::invites::is_valid(&t.state.db, &new_token)
            .await
            .expect("valid")
    );
    let page = send(&t.app, get(&format!("/invite/{new_token}"), "")).await;
    assert!(
        !page.body.contains("name=\"password_confirm\""),
        "{}",
        page.body
    );
    let list = send(&t.app, get("/admin/deelnemers", &cookies)).await;
    assert!(list.body.contains("ingetrokken"));
    // A second revoke finds nothing to do.
    let again = send(
        &t.app,
        post(&format!("/admin/invites/{id}/intrekken"), &cookies, &form),
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn non_admin_is_forbidden() {
    let t = test_app("203.0.113.1:5000").await;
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
    // A different account each time, so the account lock does not kick in.
    let form = |n: u32| format!("csrf={csrf}&email=a{n}@b.nl&password=x");
    // Argon2 is slow in debug builds, so a slot may refill during the loop;
    // allow a little slack beyond the burst of 10.
    let mut limited_after = None;
    for attempt in 1..=14 {
        if send(&t.app, post("/login", &cookie, &form(attempt)))
            .await
            .status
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

#[tokio::test]
async fn failed_logins_lock_the_account_and_are_logged() {
    let t = test_app("100.64.0.7:5000").await;
    let token = invite(&t.state, true).await;
    let cookies = register(&t, &token, "admin@example.nl").await;
    let csrf_cookie = cookies.split("; ").next().expect("csrf");
    let form = |pw: &str| {
        format!(
            "csrf={}&email=admin@example.nl&password={pw}",
            csrf_value(csrf_cookie)
        )
    };
    for _ in 0..5 {
        let wrong = send(&t.app, post("/login", csrf_cookie, &form("fout"))).await;
        assert!(wrong.body.contains("Onbekende combinatie"));
    }
    // Locked now, even with the right password.
    let locked = send(
        &t.app,
        post("/login", csrf_cookie, &form("geheim-wachtwoord")),
    )
    .await;
    assert_eq!(locked.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        locked.body.contains("Te veel mislukte inlogpogingen"),
        "{}",
        locked.body
    );
    assert!(locked.body.contains("15 minuten"));
    assert!(cookie(&locked, "dartpijl_session").is_none());

    let logged: Vec<String> = sqlx::query_scalar("SELECT outcome FROM login_log ORDER BY id")
        .fetch_all(&t.state.db)
        .await
        .expect("log");
    assert_eq!(
        logged,
        [
            "registered",
            "failed",
            "failed",
            "failed",
            "failed",
            "failed",
            "blocked"
        ]
    );

    let page = send(&t.app, get("/admin/inlogpogingen", &cookies)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("admin@example.nl"));
    assert!(page.body.contains("geweerd"));
    assert!(page.body.contains("100.64.0.7"));
}

#[tokio::test]
async fn pages_send_security_headers() {
    let t = test_app("203.0.113.1:5000").await;
    let response = t
        .app
        .clone()
        .oneshot(get("/login", ""))
        .await
        .expect("response");
    let csp = response
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .expect("csp");
    assert!(csp.contains("script-src 'self'"));
    assert!(csp.contains("frame-ancestors 'none'"));
    let js = send(&t.app, get("/static/dartpijl.js", "")).await;
    assert_eq!(js.status, StatusCode::OK);
}

#[tokio::test]
async fn admin_reset_link_sets_a_new_password() {
    // Admin on the tailnet, participant registered separately.
    let t = test_app("100.64.0.9:5000").await;
    let admin = register(&t, &invite(&t.state, true).await, "admin@example.nl").await;
    let piet = register(&t, &invite(&t.state, false).await, "piet@example.nl").await;
    let csrf = csrf_value(admin.split("; ").next().expect("csrf")).to_owned();
    let piet_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = 'piet@example.nl'")
        .fetch_one(&t.state.db)
        .await
        .expect("id");

    // Only admins can make a link.
    let piet_csrf = csrf_value(piet.split("; ").next().expect("csrf")).to_owned();
    let refused = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{piet_id}/wachtwoord"),
            &piet,
            &format!("csrf={piet_csrf}"),
        ),
    )
    .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    let made = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{piet_id}/wachtwoord"),
            &admin,
            &format!("csrf={csrf}"),
        ),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK);
    let start = made.body.find("/wachtwoord/").expect("link shown");
    let token: String = made.body[start + "/wachtwoord/".len()..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    assert_eq!(token.len(), 64);

    // A second link replaces the first.
    let again = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{piet_id}/wachtwoord"),
            &admin,
            &format!("csrf={csrf}"),
        ),
    )
    .await;
    let start = again.body.find("/wachtwoord/").expect("link shown");
    let token2: String = again.body[start + "/wachtwoord/".len()..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    let old = send(&t.app, get(&format!("/wachtwoord/{token}"), "")).await;
    assert!(old.body.contains("ongeldig, verlopen of al gebruikt"));

    // Piet opens the link (no session) and sets a new password.
    let page = send(&t.app, get(&format!("/wachtwoord/{token2}"), "")).await;
    assert!(page.body.contains("Hoi Piet"), "{}", page.body);
    let c = cookie(&page, "dartpijl_csrf").expect("csrf").to_owned();
    let short = send(
        &t.app,
        post(
            &format!("/wachtwoord/{token2}"),
            &c,
            &format!(
                "csrf={}&password=kort&password_confirm=kort",
                csrf_value(&c)
            ),
        ),
    )
    .await;
    assert!(short.body.contains("minimaal 10 tekens"));
    let done = send(
        &t.app,
        post(
            &format!("/wachtwoord/{token2}"),
            &c,
            &format!(
                "csrf={}&password=nieuw-wachtwoord-1&password_confirm=nieuw-wachtwoord-1",
                csrf_value(&c)
            ),
        ),
    )
    .await;
    assert_eq!(done.status, StatusCode::SEE_OTHER);
    assert!(cookie(&done, "dartpijl_session").is_some());
    let resets: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM login_log WHERE outcome = 'reset'")
        .fetch_one(&t.state.db)
        .await
        .expect("log");
    assert_eq!(resets, 1);

    // The old session is gone, the link is used up, the new password works.
    let old_session = send(&t.app, get("/", &piet)).await;
    assert_eq!(old_session.location.as_deref(), Some("/login"));
    let used = send(&t.app, get(&format!("/wachtwoord/{token2}"), "")).await;
    assert!(used.body.contains("ongeldig, verlopen of al gebruikt"));
    let login = send(
        &t.app,
        post(
            "/login",
            &c,
            &format!(
                "csrf={}&email=piet@example.nl&password=nieuw-wachtwoord-1",
                csrf_value(&c)
            ),
        ),
    )
    .await;
    assert_eq!(login.status, StatusCode::SEE_OTHER);
    let audit: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_log WHERE action IN ('password_reset_link', 'password_reset')",
    )
    .fetch_one(&t.state.db)
    .await
    .expect("audit");
    assert_eq!(audit, 3);
}

#[tokio::test]
async fn admin_can_delete_a_participant_but_not_themselves() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, true).await;
    let admin = register(&t, &token, "admin@example.nl").await;
    let token = invite(&t.state, false).await;
    let piet = register(&t, &token, "piet@example.nl").await;
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = 'piet@example.nl'")
        .fetch_one(&t.state.db)
        .await
        .expect("piet");
    let admin_id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@example.nl'")
        .fetch_one(&t.state.db)
        .await
        .expect("admin");
    let csrf = csrf_value(admin.split("; ").next().expect("csrf")).to_owned();
    let form = format!("csrf={csrf}");

    let reply = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{admin_id}/verwijderen"),
            &admin,
            &form,
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);

    let reply = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{id}/verwijderen"),
            &admin,
            &form,
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert!(reply.body.contains("is verwijderd"), "{}", reply.body);
    assert!(!reply.body.contains("piet@example.nl"));
    // Their session is gone too.
    let page = send(&t.app, get("/team", &piet)).await;
    assert_ne!(page.status, StatusCode::OK);
    let audit: String =
        sqlx::query_scalar("SELECT details FROM audit_log WHERE action = 'user_deleted'")
            .fetch_one(&t.state.db)
            .await
            .expect("audit");
    assert!(audit.contains("piet@example.nl"));

    let reply = send(
        &t.app,
        post(
            &format!("/admin/deelnemers/{id}/verwijderen"),
            &admin,
            &form,
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn login_page_prefills_the_email_from_the_link() {
    let t = test_app("203.0.113.1:5000").await;
    let page = send(&t.app, get("/login?email=piet%40example.nl", "")).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains(r#"value="piet@example.nl""#),
        "{}",
        page.body
    );
}

#[tokio::test]
async fn dead_invite_links_say_why() {
    let t = test_app("203.0.113.1:5000").await;
    let page = send(&t.app, get("/invite/onzin", "")).await;
    assert!(
        page.body.contains("uitnodigingslink klopt niet"),
        "{}",
        page.body
    );

    let expired = invite(&t.state, false).await;
    sqlx::query("UPDATE invites SET expires_at = 1")
        .execute(&t.state.db)
        .await
        .expect("expire");
    let page = send(&t.app, get(&format!("/invite/{expired}"), "")).await;
    assert!(page.body.contains("is verlopen"), "{}", page.body);

    let used = invite(&t.state, false).await;
    register(&t, &used, "piet@example.nl").await;
    let page = send(&t.app, get(&format!("/invite/{used}"), "")).await;
    assert!(page.body.contains("al gebruikt"), "{}", page.body);

    let revoked = invite(&t.state, false).await;
    sqlx::query("UPDATE invites SET revoked_at = 1 WHERE uses = 0 AND expires_at > 1")
        .execute(&t.state.db)
        .await
        .expect("revoke");
    let page = send(&t.app, get(&format!("/invite/{revoked}"), "")).await;
    assert!(page.body.contains("ingetrokken"), "{}", page.body);
}

#[tokio::test]
async fn registering_shows_up_in_the_login_log() {
    let t = test_app("203.0.113.1:5000").await;
    let token = invite(&t.state, true).await;
    let admin = register(&t, &token, "admin@example.nl").await;
    let token = invite(&t.state, false).await;
    register(&t, &token, "piet@example.nl").await;
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT email, ip, outcome FROM login_log ORDER BY id")
            .fetch_all(&t.state.db)
            .await
            .expect("log");
    assert_eq!(
        rows,
        [
            (
                "admin@example.nl".into(),
                "203.0.113.1".into(),
                "registered".into()
            ),
            (
                "piet@example.nl".into(),
                "203.0.113.1".into(),
                "registered".into()
            ),
        ]
    );
    let page = send(&t.app, get("/admin/inlogpogingen", &admin)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(page.body.contains("piet@example.nl"), "{}", page.body);
    assert!(page.body.contains("aangemeld"));
    assert!(page.body.contains("Recent actief"));

    // A visit on a remembered session counts as activity.
    sqlx::query("UPDATE users SET last_seen_at = NULL")
        .execute(&t.state.db)
        .await
        .expect("reset");
    send(&t.app, get("/", &admin)).await;
    let seen: Vec<Option<i64>> = sqlx::query_scalar("SELECT last_seen_at FROM users ORDER BY id")
        .fetch_all(&t.state.db)
        .await
        .expect("seen");
    assert!(seen[0].is_some(), "admin seen");
    assert!(seen[1].is_none(), "piet not seen");
}
